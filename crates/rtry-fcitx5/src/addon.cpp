// Fcitx5 アドオンの C++ 側。
//
// Fcitx5 のアドオンは C++ のクラス (AddonFactory, InputMethodEngine) を継承して
// 作る必要があるので、その部分だけをここに置く。入力の処理はすべて Rust
// (lib.rs → rtry-core) にあり、ここは結果を Fcitx5 に反映するだけ。

#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

#include <fcitx-utils/capabilityflags.h>
#include <fcitx-utils/standardpaths.h>
#include <fcitx-utils/textformatflags.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/candidatelist.h>
#include <fcitx/event.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputcontextproperty.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <fcitx/surroundingtext.h>
#include <fcitx/text.h>
#include <fcitx/userinterface.h>

#include "rtry.h"

namespace {

using DataPtr = std::unique_ptr<RtryData, decltype(&rtry_data_free)>;

// データは Fcitx5 のデータディレクトリ (share/fcitx5/rtry) から読む
DataPtr loadData() {
    const auto &paths = fcitx::StandardPaths::global();
    const auto locate = [&paths](const char *name) {
        return paths.locate(fcitx::StandardPathsType::PkgData, name).string();
    };
    DataPtr data(rtry_data_load(locate("rtry/try.tbl").c_str(),
                                locate("rtry/mazegaki.dic").c_str(),
                                locate("rtry/config.json").c_str()),
                 &rtry_data_free);
    if (!data) {
        throw std::runtime_error("rtry: failed to load rtry/try.tbl");
    }
    return data;
}

// 入力コンテキストごとの状態
class State final : public fcitx::InputContextProperty {
public:
    explicit State(const RtryData *data) : session_(rtry_session_new(data)) {}
    ~State() override { rtry_session_free(session_); }
    RtrySession *session() const { return session_; }

private:
    RtrySession *session_;
};

class Engine final : public fcitx::InputMethodEngine {
public:
    explicit Engine(fcitx::Instance *instance)
        : data_(loadData()), factory_([this](fcitx::InputContext &) {
              return new State(data_.get());
          }) {
        instance->inputContextManager().registerProperty("rtryState",
                                                         &factory_);
    }

    void keyEvent(const fcitx::InputMethodEntry & /*entry*/,
                  fcitx::KeyEvent &event) override {
        const auto key = event.rawKey();
        if (event.isRelease() || key.isModifier()) {
            return;
        }
        auto *ic = event.inputContext();
        RtrySession *s = session(ic);
        const bool consumed = rtry_session_key(s, key.sym(), key.states());
        sync(ic);
        // 文字ヘルプ: カーソルの前の文字を渡す（アプリから取得できなければ空）
        if (rtry_session_wants_char_help(s)) {
            std::string text;
            unsigned int cursor = 0;
            if (ic->capabilityFlags().test(
                    fcitx::CapabilityFlag::SurroundingText) &&
                ic->surroundingText().isValid()) {
                text = ic->surroundingText().text();
                cursor = ic->surroundingText().cursor();
            }
            rtry_session_char_help(s, text.c_str(), cursor);
            sync(ic);
        }
        if (consumed) {
            event.filterAndAccept();
        }
    }

    void deactivate(const fcitx::InputMethodEntry &entry,
                    fcitx::InputContextEvent &event) override {
        // 入力メソッドを切り替えたときは、入力中の文字列を失わないように確定する
        if (event.type() == fcitx::EventType::InputContextSwitchInputMethod) {
            rtry_session_commit_preedit(session(event.inputContext()));
            sync(event.inputContext());
        }
        reset(entry, event);
    }

    void reset(const fcitx::InputMethodEntry & /*entry*/,
               fcitx::InputContextEvent &event) override {
        rtry_session_reset(session(event.inputContext()));
        sync(event.inputContext());
    }

    // 候補一覧でクリックされた候補を確定する
    void select(fcitx::InputContext *ic, size_t index) {
        rtry_session_select(session(ic), index);
        sync(ic);
    }

private:
    class Candidate final : public fcitx::CandidateWord {
    public:
        Candidate(Engine *engine, const char *text, size_t index)
            : fcitx::CandidateWord(fcitx::Text(text)), engine_(engine),
              index_(index) {}
        // sync が候補一覧を作り直すので、この呼び出しの後は this を使えない
        void select(fcitx::InputContext *ic) const override {
            engine_->select(ic, index_);
        }

    private:
        Engine *engine_;
        size_t index_;
    };

    RtrySession *session(fcitx::InputContext *ic) {
        return ic->propertyFor(&factory_)->session();
    }

    // セッションの状態（確定文字列・未確定文字列・候補一覧・ヘルプ）を Fcitx5 に反映する
    void sync(fcitx::InputContext *ic) {
        const RtrySession *s = session(ic);
        if (const char *commit = rtry_session_commit(s); *commit != '\0') {
            ic->commitString(commit);
        }

        auto &panel = ic->inputPanel();
        panel.reset();

        fcitx::Text preedit;
        if (const char *text = rtry_session_preedit(s); *text != '\0') {
            preedit.append(text, fcitx::TextFormatFlag::Underline);
        }
        if (const char *text = rtry_session_preedit_focus(s); *text != '\0') {
            preedit.append(text, fcitx::TextFormatFlag::HighLight);
        }
        preedit.setCursor(static_cast<int>(preedit.textLength()));
        // アプリが未確定文字列を表示できなければ、候補ウィンドウ側に表示する
        if (ic->capabilityFlags().test(fcitx::CapabilityFlag::Preedit)) {
            panel.setClientPreedit(preedit);
        } else {
            panel.setPreedit(preedit);
        }

        if (const size_t count = rtry_session_candidate_count(s); count > 0) {
            const size_t pageSize = rtry_page_size();
            const size_t selected = rtry_session_candidate_selected(s);
            std::vector<std::string> labels;
            for (size_t i = 0; i < pageSize; i++) {
                labels.emplace_back(rtry_session_candidate_label(s, i));
            }
            auto list = std::make_unique<fcitx::CommonCandidateList>();
            list->setPageSize(static_cast<int>(pageSize));
            list->setLabels(labels);
            list->setLayoutHint(fcitx::CandidateLayoutHint::Vertical);
            for (size_t i = 0; i < count; i++) {
                list->append<Candidate>(this, rtry_session_candidate(s, i), i);
            }
            list->setGlobalCursorIndex(static_cast<int>(selected));
            list->setPage(static_cast<int>(selected / pageSize));
            panel.setCandidateList(std::move(list));
        }

        if (const char *aux = rtry_session_aux(s); *aux != '\0') {
            panel.setAuxUp(fcitx::Text(aux));
        }

        ic->updatePreedit();
        ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
    }

    DataPtr data_;
    fcitx::FactoryFor<State> factory_;
};

class Factory final : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override {
        return new Engine(manager->instance());
    }
};

} // namespace

// Fcitx5 が探すシンボル (fcitx_addon_factory_instance_rtry) は Rust 側が公開し、
// そこからこの関数を呼ぶ（Rust の cdylib は Rust で定義したシンボルしか公開しないため）
extern "C" fcitx::AddonFactory *rtry_fcitx5_addon_factory() {
    static Factory factory;
    return &factory;
}
