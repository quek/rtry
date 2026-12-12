{
  description = "rtry - Try-Code input method (Fcitx5 addon)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      forAllSystems = nixpkgs.lib.genAttrs [
        "x86_64-linux"
        "aarch64-linux"
      ];
    in
    {
      # Fcitx5 のアドオンは本体と同じ nixpkgs でビルドする必要がある（C++ ABI）。
      # システム側の flake では `inputs.rtry.inputs.nixpkgs.follows = "nixpkgs"` を指定する。
      packages = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        rec {
          fcitx5-rtry = pkgs.callPackage ./nix/fcitx5-rtry.nix { };
          default = fcitx5-rtry;
        }
      );

      devShells = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            inputsFrom = [ self.packages.${system}.fcitx5-rtry ];
            packages = [
              pkgs.clippy
              pkgs.rustfmt
            ];
          };
        }
      );
    };
}
