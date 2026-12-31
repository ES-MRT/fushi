{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.barrierkit = {
    url = "github:ES-MRT/barrierkit/b68aaef3fe6dc156b8bb9513684c000dcb69d123";
    inputs.nixpkgs.follows = "nixpkgs";
    inputs.crane.follows = "crane";
  };
  inputs.crane.url = "github:ipetkov/crane";

  outputs =
    { self, nixpkgs, barrierkit, crane }:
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
          craneLib = crane.mkLib pkgs;
          commonArgs = {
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
            strictDeps = true;
            doCheck = false;
            NIX_OUTPATH_USED_AS_RANDOM_SEED = "fushi";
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
          };
        in
        {
          default = craneLib.buildPackage (commonArgs // {
            cargoArtifacts = craneLib.buildDepsOnly (commonArgs // {
              buildPhaseCargoCommand = "cargoWithProfile build --locked";
            });
            postInstall = ''
              install -Dm644 data/org.malaysia.Fushi.desktop -t $out/share/applications
              install -Dm644 data/org.malaysia.Fushi.service data/org.freedesktop.FileManager1.service data/org.malaysia.Fushi.Tools.service data/org.freedesktop.impl.portal.desktop.fushi.service -t $out/share/dbus-1/services
              install -Dm644 data/fushi.portal -t $out/share/xdg-desktop-portal/portals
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
                  pkgs.curl
                  pkgs.vulkan-loader
                  pkgs.libglvnd
                  pkgs.wayland
                  pkgs.libxkbcommon
                ]
              } $out/bin/fushi
            '';
          });
        }
      );
    };
}
