{
  lib,
  rustPlatform,
  pkg-config,
  fcitx5,
}:

rustPlatform.buildRustPackage {
  pname = "fcitx5-rtry";
  version = "0.1.0";

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../crates
      ../data
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  nativeBuildInputs = [ pkg-config ];
  buildInputs = [ fcitx5 ];

  # ワークスペースには Windows 専用クレートがあるので、対象を絞る
  cargoBuildFlags = [
    "-p"
    "rtry-fcitx5"
  ];
  cargoTestFlags = [
    "-p"
    "rtry-core"
    "-p"
    "rtry-fcitx5"
  ];

  installPhase = ''
    runHook preInstall
    sh crates/rtry-fcitx5/install.sh \
      "$(find target -path '*/release/librtry_fcitx5.so' | head -n1)" "$out"
    runHook postInstall
  '';

  # インストールしたアドオンを実際の Fcitx5 にロードして動作を確認する
  doInstallCheck = true;
  installCheckPhase = ''
    runHook preInstallCheck
    sh crates/rtry-fcitx5/tests/run.sh "$out"
    runHook postInstallCheck
  '';

  meta = {
    description = "Try-Code (T-Code 拡張) input method for Fcitx5";
    homepage = "https://github.com/quek/rtry";
    license = lib.licenses.gpl3Plus;
    platforms = lib.platforms.linux;
  };
}
