// 実際の Fcitx5 にアドオンをロードし、テスト用フロントエンドからキーを送って
// 確定文字列までを確認する。
// 使い方: addon_test <インストール先> <tests/data>

#include <filesystem>
#include <memory>
#include <string>
#include <string_view>

#include <fcitx-utils/capabilityflags.h>
#include <fcitx-utils/eventdispatcher.h>
#include <fcitx-utils/key.h>
#include <fcitx-utils/log.h>
#include <fcitx-utils/testing.h>
#include <fcitx/addonmanager.h>
#include <fcitx/candidatelist.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputpanel.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputmethodgroup.h>
#include <fcitx/inputmethodmanager.h>
#include <fcitx/instance.h>
#include <fcitx/surroundingtext.h>
#include <fcitx-module/testfrontend/testfrontend_public.h>

using namespace fcitx;

namespace {

class Tester {
public:
    explicit Tester(Instance &instance)
        : frontend_(instance.addonManager().addon("testfrontend")) {
        FCITX_ASSERT(frontend_);
        // keyboard-us (テスト用 IM) と rtry を登録し、rtry に切り替える
        auto group = instance.inputMethodManager().currentGroup();
        group.inputMethodList().clear();
        group.inputMethodList().emplace_back("keyboard-us");
        group.inputMethodList().emplace_back("rtry");
        group.setDefaultInputMethod("rtry");
        instance.inputMethodManager().setGroup(group);

        uuid_ = frontend_->call<ITestFrontend::createInputContext>("testapp");
        ic_ = instance.inputContextManager().findByUUID(uuid_);
        ic_->focusIn();
        instance.setCurrentInputMethod(ic_, "rtry", false);
        FCITX_ASSERT(instance.inputMethod(ic_) == "rtry")
            << "current input method: " << instance.inputMethod(ic_);
    }

    // キーを 1 つ押す。戻り値はアドオンがキーを消費したかどうか
    bool press(const Key &key) {
        return frontend_->call<ITestFrontend::sendKeyEvent>(uuid_, key, false);
    }

    // ASCII のキー列を順に押し、すべて消費されることを確認する
    void type(std::string_view keys) {
        for (const char c : keys) {
            FCITX_ASSERT(press(Key(static_cast<KeySym>(c)))) << "key: " << c;
        }
    }

    // これ以降の確定文字列を、この順で期待する
    void expectCommit(const std::string &text) {
        frontend_->call<ITestFrontend::pushCommitExpectation>(text);
    }

    InputContext *ic() { return ic_; }

    // 表示中の未確定文字列（アプリ側・候補ウィンドウ側のどちらに出ていても）
    std::string preedit() {
        const auto &panel = ic_->inputPanel();
        return panel.clientPreedit().toString() + panel.preedit().toString();
    }

    // 表示中の補助テキスト（ストロークヘルプ）
    std::string aux() { return ic_->inputPanel().auxUp().toString(); }

    std::shared_ptr<CandidateList> candidates() {
        return ic_->inputPanel().candidateList();
    }

private:
    AddonInstance *frontend_;
    ICUUID uuid_;
    InputContext *ic_;
};

void testDirectInput(Tester &t) {
    // 2 打鍵
    t.expectCommit("ヲ");
    t.type("1q");
    // 3 打鍵 (Space 始まり)
    t.expectCommit("○");
    t.type(" 00");
    // Space Space はスペース
    t.expectCommit(" ");
    t.type("  ");
    // キー + Space はそのキーの文字
    t.expectCommit("a");
    t.type("a ");

    // 配列に無いキー、修飾キー付きのキーはアプリに渡す
    FCITX_ASSERT(!t.press(Key("minus")));
    FCITX_ASSERT(!t.press(Key("Return")));
    FCITX_ASSERT(!t.press(Key("Control+c")));
    FCITX_ASSERT(!t.press(Key("Shift+A")));

    // 打鍵の途中の BackSpace は打鍵の取り消しだけ行う
    t.type("1");
    FCITX_ASSERT(t.press(Key("BackSpace")));
    FCITX_ASSERT(!t.press(Key("BackSpace")));
    t.expectCommit("ヲ");
    t.type("1q");
}


// 「きしゃ」「あきらめない」の打鍵列 (data/try.tbl)
constexpr std::string_view KISHA = "hrjstt";
constexpr std::string_view AKIRAMENAI = "yfhriglclghd";

void testMazegaki(Tester &t, Instance &instance) {
    // fj で読みの入力を始め、読みは未確定文字列になる
    t.type("fj");
    FCITX_ASSERT(t.preedit() == "△") << t.preedit();
    t.type(KISHA);
    FCITX_ASSERT(t.preedit() == "△きしゃ") << t.preedit();
    FCITX_ASSERT(!t.candidates());

    // Space Space で変換し、Fcitx5 の候補一覧に出る
    t.type("  ");
    auto candidates = t.candidates();
    FCITX_ASSERT(candidates);
    // 辞書の「きしゃ」6 件 + 活用語「きし―」+「ゃ」の 1 件
    FCITX_ASSERT(candidates->toBulk()->totalSize() == 7)
        << candidates->toBulk()->totalSize();
    FCITX_ASSERT(candidates->candidate(0).text().toString() == "記者");
    FCITX_ASSERT(candidates->label(0).toString() == "a. ");
    FCITX_ASSERT(candidates->cursorIndex() == 0);
    FCITX_ASSERT(t.preedit() == "△記者") << t.preedit();

    // Space で次の候補、Return で確定
    t.type(" ");
    FCITX_ASSERT(t.candidates()->cursorIndex() == 1);
    FCITX_ASSERT(t.preedit() == "△汽車") << t.preedit();
    t.expectCommit("汽車");
    FCITX_ASSERT(t.press(Key("Return")));
    FCITX_ASSERT(t.preedit().empty()) << t.preedit();
    FCITX_ASSERT(!t.candidates());

    // 上下キーで移動し、ラベルのキーで確定
    t.type("fj");
    t.type(KISHA);
    t.type("  ");
    FCITX_ASSERT(t.press(Key("Down")));
    FCITX_ASSERT(t.press(Key("Down")));
    FCITX_ASSERT(t.press(Key("Up")));
    FCITX_ASSERT(t.candidates()->cursorIndex() == 1);
    t.expectCommit("貴社");
    t.type("d");

    // 候補一覧でのクリック
    t.type("fj");
    t.type(KISHA);
    t.type("  ");
    t.expectCommit("帰社");
    t.candidates()->candidate(3).select(t.ic());
    FCITX_ASSERT(t.preedit().empty()) << t.preedit();
    FCITX_ASSERT(!t.candidates());

    // Escape で読みの入力に戻り、もう一度 Escape で破棄する
    t.type("fj");
    t.type(KISHA);
    t.type("  ");
    FCITX_ASSERT(t.press(Key("Escape")));
    FCITX_ASSERT(t.preedit() == "△きしゃ") << t.preedit();
    FCITX_ASSERT(!t.candidates());
    FCITX_ASSERT(t.press(Key("BackSpace")));
    FCITX_ASSERT(t.preedit() == "△きし") << t.preedit();
    FCITX_ASSERT(t.press(Key("Escape")));
    FCITX_ASSERT(t.preedit().empty()) << t.preedit();
    FCITX_ASSERT(!t.press(Key("Escape")));

    // 活用語は活用形のまま変換できる
    t.type("fj");
    t.type(AKIRAMENAI);
    t.type("  ");
    FCITX_ASSERT(t.preedit() == "△諦めない") << t.preedit();
    t.expectCommit("諦めない");
    FCITX_ASSERT(t.press(Key("Return")));

    // 候補を確定せずに次の打鍵を始めると、選択中の候補が確定する
    t.type("fj");
    t.type(KISHA);
    t.type("  ");
    t.expectCommit("記者");
    t.type("1");
    t.expectCommit("ヲ");
    t.type("q");

    // 読みの入力中に入力メソッドを切り替えると、読みをそのまま確定する
    t.type("fj");
    t.type(KISHA);
    t.expectCommit("きしゃ");
    instance.setCurrentInputMethod(t.ic(), "keyboard-us", false);
    FCITX_ASSERT(t.preedit().empty()) << t.preedit();
    instance.setCurrentInputMethod(t.ic(), "rtry", false);

    // リセット（フォーカス移動など）では読みを破棄する
    t.type("fj");
    t.type(KISHA);
    t.ic()->reset();
    FCITX_ASSERT(t.preedit().empty()) << t.preedit();
    t.expectCommit("ヲ");
    t.type("1q");
}


void testStrokeHelp(Tester &t) {
    // 55: アプリからカーソルの前の文字を取得できなければ、最後に確定した文字が対象
    t.expectCommit("ヲ");
    t.type("1q");
    t.type("55");
    FCITX_ASSERT(t.aux() == "ヲ:1 → q") << t.aux();
    // 次の入力で消える
    FCITX_ASSERT(!t.press(Key("Return")));
    FCITX_ASSERT(t.aux().empty()) << t.aux();
    // 44: 最後のヘルプをもう一度表示する
    t.type("44");
    FCITX_ASSERT(t.aux() == "ヲ:1 → q") << t.aux();

    // 55: アプリからカーソルの前の文字を取得できれば、その文字が対象
    t.ic()->setCapabilityFlags(CapabilityFlag::SurroundingText);
    t.ic()->surroundingText().setText("記者", 1, 1);
    t.ic()->updateSurroundingText();
    t.type("55");
    FCITX_ASSERT(t.aux() == "記:y → i") << t.aux();
    t.ic()->setCapabilityFlags(CapabilityFlag::NoFlag);

    // 交ぜ書き変換で確定した候補の打ち方を表示する
    t.type("fj");
    t.type(KISHA);
    t.type("  ");
    FCITX_ASSERT(t.aux().empty()) << t.aux();
    t.expectCommit("記者");
    FCITX_ASSERT(t.press(Key("Return")));
    FCITX_ASSERT(t.aux() == "記:y → i  者:i → r") << t.aux();
}

} // namespace

int main(int argc, char *argv[]) {
    FCITX_ASSERT(argc == 3) << "usage: addon_test <prefix> <tests/data>";
    setupTestingEnvironmentPath(std::filesystem::path(argv[1]), {"lib/fcitx5"},
                                {"share/fcitx5", argv[2]});

    char arg0[] = "addon_test";
    char arg1[] = "--disable=all";
    char arg2[] = "--enable=testim,testfrontend,rtry";
    char *args[] = {arg0, arg1, arg2};
    Instance instance(FCITX_ARRAY_SIZE(args), args);
    instance.addonManager().registerDefaultLoader(nullptr);
    instance.eventDispatcher().schedule([&instance]() {
        Tester tester(instance);
        testDirectInput(tester);
        testMazegaki(tester, instance);
        testStrokeHelp(tester);
        instance.exit();
    });
    instance.exec();
    return 0;
}
