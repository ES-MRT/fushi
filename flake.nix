{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.barrierkit = {
    url = "github:ES-MRT/barrierkit/b68aaef3fe6dc156b8bb9513684c000dcb69d123";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs =
    { self, nixpkgs, barrierkit }:
    let
      forAllSystems = nixpkgs.lib.genAttrs [
        "aarch64-linux"
        "x86_64-linux"
      ];
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.rustPlatform.buildRustPackage {
            pname = "fushi";
            version = "0.1.0";
            src = pkgs.lib.fileset.toSource {
              root = ./.;
              fileset = pkgs.lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./i18n.toml
                ./i18n
                ./src
                ./data
              ];
            };
            cargoLock = {
              lockFile = ./Cargo.lock;
              allowBuiltinFetchGit = true;
            };
            nativeBuildInputs = [
              pkgs.pkg-config
              pkgs.rustPlatform.bindgenHook
            ];
            buildInputs = with pkgs; [
              fontconfig
              freetype
              libglvnd
              libheif
              libxkbcommon
              wayland
            ];
            SKIA_BINARIES_URL = "file://${barrierkit.packages.${system}.skia-binaries}/skia-binaries.tar.gz";
            doCheck = false;
            postInstall = ''
              install -Dm644 data/org.malaysia.Fushi.desktop -t $out/share/applications
              install -Dm644 data/org.malaysia.Fushi.service data/org.freedesktop.FileManager1.service data/org.malaysia.Fushi.Tools.service -t $out/share/dbus-1/services
              install -Dm644 data/org.malaysia.Fushi.provider -t $out/share/malaysia/tool-providers
              install -Dm644 data/fushi.service -t $out/share/systemd/user
              install -Dm644 data/org.malaysia.Fushi.metainfo.xml -t $out/share/metainfo
              mkdir -p $out/share/icons
              cp -r data/icons/hicolor $out/share/icons/
              substituteInPlace $out/share/applications/org.malaysia.Fushi.desktop --replace-fail "Exec=fushi" "Exec=$out/bin/fushi"
              substituteInPlace $out/share/dbus-1/services/*.service $out/share/systemd/user/fushi.service --replace-fail /usr/bin/fushi $out/bin/fushi
            '';
            postFixup = ''
              patchelf --add-rpath ${
                pkgs.lib.makeLibraryPath [
                  pkgs.vulkan-loader
                  pkgs.libglvnd
                  pkgs.wayland
                  pkgs.libxkbcommon
                ]
              } $out/bin/fushi
            '';
          };
        }
      );
    };
}
