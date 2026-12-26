{
  description = "Rust and TLA+ development environment for Chatty";

  inputs.nixpkgs.url = "https://flakehub.com/f/NixOS/nixpkgs/0";

  outputs =
    { self, ... }@inputs:
    let
      inherit (inputs.nixpkgs) lib;
      toolchain = (builtins.fromTOML (builtins.readFile ./rust-toolchain.toml)).toolchain;

      supportedSystems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];

      forEachSupportedSystem =
        f:
        lib.genAttrs supportedSystems (
          system:
          f {
            inherit system;
            pkgs = import inputs.nixpkgs {
              inherit system;
              config.allowUnfree = true;
            };
          }
        );
    in
    {
      devShells = forEachSupportedSystem (
        { pkgs, system }:
        let
          tla = pkgs.tlaplus18;
          tlaLint = pkgs.writeShellScriptBin "tlalint" ''
            exec ${tla}/bin/tlasany -error-codes "$@"
          '';

          tlaLsp = pkgs.rustPlatform.buildRustPackage rec {
            pname = "tla_lsp";
            version = "0.1.1";
            src = pkgs.fetchurl {
              url = "https://github.com/Tombert/TLA-Language-Server-Protocol/releases/download/${version}/tla_lsp-${version}-source.tar.gz";
              hash = "sha256-SFFZtcnDxmzj1pp/XRtG57KVJ9LT8Ijz85qSOrurahc=";
            };
            cargoHash = "sha256-FD0e2sNcmqmzu8p9E/pgBP01VHnK3Cit8WjrF5W6Ikc=";

            # Use the same SANY for the server's integration tests and editor diagnostics.
            nativeBuildInputs = [ pkgs.makeWrapper ];
            JAVA = "${pkgs.jre}/bin/java";
            TLA_TOOLS_JAR = "${tla}/share/java/tla2tools.jar";
            postInstall = ''
              wrapProgram "$out/bin/tla_lsp" --set JAVA "$JAVA" --set TLA_TOOLS_JAR "$TLA_TOOLS_JAR"
            '';
          };

          # Tree-sitter discovers queries in the source and loads the prebuilt parser separately.
          grammar = pkgs.tree-sitter-grammars.tree-sitter-tlaplus;
          parsers = pkgs.linkFarm "tla-parsers" {
            tree-sitter-tlaplus = grammar.src;
            "tlaplus${pkgs.stdenv.hostPlatform.extensions.sharedLibrary}" = "${grammar}/parser";
          };
          config = pkgs.writeText "tree-sitter.json" (
            builtins.toJSON {
              parser-directories = [ parsers ];
            }
          );
          tlaHighlight = pkgs.writeShellScriptBin "tlahighlight" ''
            export TREE_SITTER_LIBDIR=${parsers}
            exec ${pkgs.tree-sitter}/bin/tree-sitter highlight --config-path ${config} "$@"
          '';
        in
        {
          agent = pkgs.mkShellNoCC {
            packages = [
              pkgs.docker-client
              pkgs.python3
            ]
            ++ lib.optionals pkgs.stdenv.hostPlatform.isDarwin [ pkgs.colima ];
          };

          default =
            assert lib.assertMsg (
              pkgs.rustc.version == toolchain.channel
            ) "Update the locked nixpkgs and rust-toolchain.toml together";
            pkgs.mkShell {
              packages = [
                self.formatter.${system}
                pkgs.rustc
                pkgs.cargo
                pkgs.rustfmt
                pkgs.clippy
                pkgs.python3
                pkgs.sqlite
                tla
                tlaLint
                tlaLsp
                pkgs.tlafmt
                tlaHighlight
              ];
            };
        }
      );

      formatter = forEachSupportedSystem ({ pkgs, ... }: pkgs.nixfmt);
    };
}
