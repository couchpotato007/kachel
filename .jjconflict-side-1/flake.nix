{
  description = "Kachel development shell and the kachel package";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    crane.url = "github:ipetkov/crane";
    # Claude Code in a bubblewrap sandbox (`nix run .#jailed-claude-code`).
    jailed-agents = {
      url = "github:andersonjoseph/jailed-agents";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = {
    self,
    nixpkgs,
    rust-overlay,
    crane,
    jailed-agents,
  }: let
    systems = ["x86_64-linux" "aarch64-linux"];
    forAllSystems = f:
      nixpkgs.lib.genAttrs systems (system:
        f (import nixpkgs {
          inherit system;
          overlays = [rust-overlay.overlays.default];
        }));
    # The run-time libraries: wgpu dlopens libvulkan, and wayland-sys dlopens libwayland-client at run time. The devshell
    # sets LD_LIBRARY_PATH to this list, and the `kachel` package puts it on the binary's run path (ADR 0065).
    # libpipewire-0.3 is dlopened by `kachel/audio` at its first use (ADR 0113), so it is not a needed library of the binary.
    # libpam is opened by `kachel-lock` at the first check (ADR 0117); its modules (pam_exec, pam_permit, pam_deny) are the tests' services.
    runtimeLibraries = pkgs: pkgs.lib.makeLibraryPath [pkgs.vulkan-loader pkgs.wayland pkgs.libxkbcommon pkgs.pipewire pkgs.linux-pam];
    # The pinned toolchain, for the devshell and the package.
    toolchain = pkgs: pkgs.rust-bin.stable.latest.default;
    # The `kachel` binary (`nix build .#kachel`). A run path lets it find the run-time libraries outside the devshell,
    # without `LD_LIBRARY_PATH`, which would leak into the processes the shell spawns. The tests run in the devshell
    # (they need lavapipe and sway), so `doCheck` is off. crane builds the dependencies as a derivation of their own, which
    # is kept until Cargo.lock, a Cargo.toml or the toolchain changes: a change in crates/ compiles only the kachel crates.
    kachel = pkgs: let
      craneLib = (crane.mkLib pkgs).overrideToolchain toolchain;
      common = {
        pname = "kachel";
        version = "0.1.0";
        # Only what the build reads: the workspace manifests, the crates (the bundled fonts and shaders are in crates/) and
        # the language reference and the feature guides that `kachel doc` embeds (ADR 0061).
        src = pkgs.lib.fileset.toSource {
          root = ./.;
          fileset = pkgs.lib.fileset.unions [./Cargo.toml ./Cargo.lock ./crates ./docs/LANGUAGE.md ./docs/guides];
        };
        cargoExtraArgs = "--locked -p kachel-cli";
        strictDeps = true;
        doCheck = false;
        nativeBuildInputs = [pkgs.pkg-config];
        # libxkbcommon for the keyboard input of the Wayland backend (#116).
        buildInputs = [pkgs.libxkbcommon];
      };
    in
      craneLib.buildPackage (common
        // {
          cargoArtifacts = craneLib.buildDepsOnly common;
          nativeBuildInputs = common.nativeBuildInputs ++ [pkgs.patchelf];
          postFixup = ''
            patchelf --add-rpath ${runtimeLibraries pkgs} $out/bin/kachel
          '';
        });
    # The Neovim plugin with the compiled grammar (ADR 0086): `vim.extraPlugins` in nvf takes it as it is. Neovim
    # compiles nothing; the grammar's `parser` is copied to `parser/kachel.so`, where the plugin looks for it.
    kachel-nvim = pkgs: let
      grammar = pkgs.tree-sitter.buildGrammar {
        language = "kachel";
        version = "0.1.0";
        src = ./editors/tree-sitter-kachel;
      };
    in
      pkgs.vimUtils.buildVimPlugin {
        pname = "kachel-nvim";
        version = "0.1.0";
        src = ./editors/nvim;
        postInstall = ''
          mkdir -p $out/parser
          cp ${grammar}/parser $out/parser/kachel.so
        '';
      };
    # Claude Code in a sandbox (docs/agents/jailed-claude-code.md). It sees the folder it is started in, `~/.claude`, the Nix
    # daemon and a home of its own, which keeps cargo's and Kachel's caches between runs; nothing else of the real home.
    # `enableNix` is a parameter because the bind of the daemon's socket fails on a machine without a daemon.
    jailed-claude-code = pkgs: {
      enableNix ? true,
    }: let
      agents = jailed-agents.lib.${pkgs.stdenv.hostPlatform.system};
      inherit (agents.internals.jail.combinators) add-runtime noescape persist-home ro-bind try-readonly;
    in
      agents.makeJailedClaudeCode {
        inherit enableNix;
        enableGitWorktrees = {
          enable = true;
          mountGitConfig = true;
        };
        extraPkgs = [pkgs.gh pkgs.python3];
        extraJailOptions = [
          (persist-home "kachel")
          # The first line of the repo's scripts.
          (ro-bind "${pkgs.coreutils}/bin/env" "/usr/bin/env")
          (try-readonly (noescape "~/.config/git"))
          # The binds of `~/.claude` and `~/.claude.json` fail on a machine where Claude Code has never run.
          (add-runtime ''
            mkdir -p ~/.claude
            [ -e ~/.claude.json ] || echo '{}' > ~/.claude.json
          '')
        ];
        # The token is given at the start. The SSH keys stay outside, so git reaches GitHub over HTTPS with the token.
        fwdEnv = ["GH_TOKEN" "COLORTERM"];
        env = {
          NIX_CONFIG = "experimental-features = nix-command flakes";
          GIT_CONFIG_COUNT = "2";
          GIT_CONFIG_KEY_0 = "url.https://github.com/.insteadOf";
          GIT_CONFIG_VALUE_0 = "git@github.com:";
          GIT_CONFIG_KEY_1 = "credential.https://github.com.helper";
          GIT_CONFIG_VALUE_1 = "!gh auth git-credential";
        };
      };
    jailed-opencode = pkgs: {
      enableNix ? true,
    }: let
      agents = jailed-agents.lib.${pkgs.stdenv.hostPlatform.system};
      inherit (agents.internals.jail.combinators) add-runtime noescape persist-home ro-bind try-readonly;
    in
      agents.makeJailedOpencode {
        inherit enableNix;
        enableGitWorktrees = {
          enable = true;
          mountGitConfig = true;
        };
        extraPkgs = [pkgs.gh pkgs.python3];
        extraJailOptions = [
          (persist-home "kachel")
          # The first line of the repo's scripts.
          (ro-bind "${pkgs.coreutils}/bin/env" "/usr/bin/env")
          (try-readonly (noescape "~/.config/git"))
        ];
        # The token is given at the start. The SSH keys stay outside, so git reaches GitHub over HTTPS with the token.
        fwdEnv = ["GH_TOKEN" "COLORTERM"];
        env = {
          NIX_CONFIG = "experimental-features = nix-command flakes";
          GIT_CONFIG_COUNT = "2";
          GIT_CONFIG_KEY_0 = "url.https://github.com/.insteadOf";
          GIT_CONFIG_VALUE_0 = "git@github.com:";
          GIT_CONFIG_KEY_1 = "credential.https://github.com.helper";
          GIT_CONFIG_VALUE_1 = "!gh auth git-credential";
        };
      };
    # The shell `prompt` (ADR 0123): the packaged Kachel with the shell's files. `nix run .#prompt` starts it. Its files are in the
    # store and never change, so nothing watches them. `kachel call` finds the running shell as any other. The folder in the store is named
    # `prompt`, as the one of the Home Manager module: `prompt/measure.sh --session` finds the shell by it.
    prompt = pkgs: let
      files = pkgs.lib.fileset.toSource {
        root = ./prompt;
        fileset =
          pkgs.lib.fileset.difference ./prompt
          (pkgs.lib.fileset.unions (map pkgs.lib.fileset.maybeMissing [./prompt/tests ./prompt/fakes ./prompt/gallery ./prompt/nix ./prompt/FINDINGS.md]));
      };
    in
      pkgs.writeShellScriptBin "prompt" ''
        exec ${kachel pkgs}/bin/kachel run --no-reload ${builtins.path {
          name = "prompt";
          path = files;
        }} "$@"
      '';
  in {
    devShells = forAllSystems (pkgs: {
      default = pkgs.mkShell {
        packages = [
          ((toolchain pkgs).override {
            extensions = ["rustfmt" "clippy"];
          })
          # Headless Wayland compositor and screenshot tool for the integration test of the Wayland backend (ADR 0032).
          pkgs.sway
          pkgs.grim
          # Profiler for the JIT (ADR 0057, 83-A): `perf record` / `perf report` on `kachel run`.
          pkgs.perf
          # Vulkan loader and tools for the wgpu renderer (ADR 0037); vulkaninfo checks the ICD below.
          pkgs.vulkan-loader
          pkgs.vulkan-tools
          # Keyboard input on Wayland (ADR 0032 amendment, #116): libxkbcommon for the build (the xkbcommon feature of
          # smithay-client-toolkit, found through pkg-config), and wtype, which the sway test types keys with.
          pkgs.libxkbcommon
          pkgs.pkg-config
          pkgs.wtype
          # The clipboard of the sway tests (ADR 0101, #255, point 12): wl-copy sets a text, and wl-paste reads it
          # back.
          pkgs.wl-clipboard
          # A fast linker for the debug and test binaries (about 30 MB each).
          pkgs.mold
          # The shells that load the completions of `kachel completions` in the suite (tests/usage.rs). The bash of
          # `mkShell` is built without programmable completion, so it has no `complete`.
          pkgs.bashInteractive
          pkgs.zsh
          pkgs.fish
          # The grammar of the editors (ADR 0086): `tree-sitter generate` writes its parser, and the suite parses with it.
          pkgs.tree-sitter
          # The headless Neovim of the plugin test (tests/neovim.rs, ADR 0086). The plugin needs Neovim 0.11 or later.
          pkgs.neovim-unwrapped
          # The nested niri of the Wayland tests (ADR 0032 amendment, #260): niri runs inside the headless sway, with its own
          # session bus (dbus-daemon, dbus-send and dbus-monitor from pkgs.dbus), and `scripts/nested-niri.sh` starts it.
          pkgs.niri
          pkgs.dbus
          # notify-send, for the notification tests of the later D-Bus tickets (M13).
          pkgs.libnotify
          # setpriv: the nested setup ends its children with the script (--pdeathsig).
          pkgs.util-linux
          # The private PipeWire and WirePlumber of the audio tests (ADR 0113, #287): scripts/private-pipewire.sh starts them with
          # virtual devices, and wpctl and pw-cat drive them. The library itself is found at run time (runtimeLibraries).
          pkgs.pipewire
          pkgs.wireplumber
          # libpam of the session lock (ADR 0117, #307): kachel-lock opens libpam.so.0 and the test modules.
          pkgs.linux-pam
        ];
        # wgpu dlopens libvulkan and libwayland at run time.
        LD_LIBRARY_PATH = runtimeLibraries pkgs;
        # Mesa's lavapipe, pinned by flake.lock, for headless wgpu (ADR 0037). Do NOT set VK_ICD_FILENAMES
        # globally: the real GPU driver must stay the default; headless callers set it to this value. kachel itself never
        # sets VK_ICD_FILENAMES; for a run on a display it sets VK_LOADER_DRIVERS_DISABLE to hide lavapipe and dzn (ADR 0066).
        KACHEL_LAVAPIPE_ICD = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.${pkgs.stdenv.hostPlatform.uname.processor}.json";
        # Mesa's EGL vendor files for the nested niri (#260): the script points __EGL_VENDOR_LIBRARY_DIRS at them for niri
        # alone, as with lavapipe above, so that the variable is not set globally.
        KACHEL_MESA_EGL = "${pkgs.mesa}/share/glvnd/egl_vendor.d";
        # Link with mold (gcc passes -fuse-ld on). Jobs: cargo's default, one per core.
        CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS = "-C link-arg=-fuse-ld=mold";
        # Build output goes to disk, not a RAM-backed /tmp.
        shellHook = ''
          export CARGO_TARGET_DIR="$HOME/.cache/kachel-target"
        '';
      };
    });

    packages = forAllSystems (pkgs: {
      default = kachel pkgs;
      kachel = kachel pkgs;
      kachel-nvim = kachel-nvim pkgs;
      jailed-claude-code = jailed-claude-code pkgs {};
      jailed-opencode = jailed-opencode pkgs {};
      prompt = prompt pkgs;
    });

    # `programs.prompt` for home-manager: the shell of this repository.
    homeManagerModules.default = {
      lib,
      pkgs,
      ...
    }: {
      imports = [./prompt/nix/home-manager.nix];
      programs.prompt.package = lib.mkDefault self.packages.${pkgs.stdenv.hostPlatform.system}.kachel;
    };
  };
}
