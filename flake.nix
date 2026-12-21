{
  description = "VERYON DE Wayland compositor and control client";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };

      # Libraries the compositor opens at runtime with dlopen (wayland-sys,
      # xkbcommon-dl and winit's EGL loader). They are not linked, so they must
      # be on the rpath of the installed binary and on LD_LIBRARY_PATH for the
      # headless tests and development shells.
      runtimeLibs = [
        pkgs.wayland pkgs.libxkbcommon pkgs.libGL pkgs.libffi
        # Standalone session: input, hotplug, GBM buffers, seat access, KMS.
        pkgs.libinput pkgs.udev pkgs.libgbm pkgs.seatd pkgs.libdrm
        # Nested in an X11 session.
        pkgs.libx11 pkgs.libxcursor pkgs.libxi pkgs.libxcb
      ];
      runtimeLibPath = pkgs.lib.makeLibraryPath runtimeLibs;

      veryon = pkgs.rustPlatform.buildRustPackage {
        pname = "veryon-wm";
        version = "0.5.0";
        src = self;

        cargoLock.lockFile = ./Cargo.lock;
        cargoBuildFlags = [ "--workspace" "--locked" ];
        cargoTestFlags = [ "--workspace" "--locked" ];

        nativeBuildInputs = [ pkgs.pkg-config ];
        buildInputs = runtimeLibs;

        # The headless suite drives the compositor with real Wayland clients.
        preCheck = ''
          export LD_LIBRARY_PATH="${runtimeLibPath}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
          export XDG_RUNTIME_DIR="$(mktemp -d)"
        '';

        # MIT requires shipping the copyright notice.
        postInstall = ''
          install -Dm644 LICENSE "$out/share/licenses/veryon-wm/LICENSE"
          install -Dm644 crates/veryon/assets/OFL-Inter.txt \
            "$out/share/licenses/veryon-wm/OFL-Inter.txt"
        '';

        # The default cargo install hook installs both binaries (`veryon`,
        # `veryonctl`) from the target-specific release directory.
        postFixup = ''
          patchelf --add-rpath "${runtimeLibPath}" "$out/bin/veryon"
        '';

        meta = {
          description = "A lightweight, scrollable tiling Wayland compositor";
          homepage = "https://github.com/pabl0conepc-alt/Veryon-WM";
          license = pkgs.lib.licenses.mit;
          mainProgram = "veryon";
          platforms = [ system ];
        };
      };
    in {
      packages.${system} = {
        default = veryon;
        veryon-wm = veryon;
      };

      # `nix develop`: cargo with clippy and rustfmt, and the runtime libraries
      # on LD_LIBRARY_PATH so `cargo test --workspace` runs the headless suite.
      devShells.${system}.default = pkgs.mkShell {
        inputsFrom = [ veryon ];
        packages = [ pkgs.clippy pkgs.rustfmt ];
        LD_LIBRARY_PATH = runtimeLibPath;
      };
    };
}
