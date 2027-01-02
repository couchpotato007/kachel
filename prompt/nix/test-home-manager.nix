## The test of the Home Manager module: it is evaluated with `lib.evalModules` and three small stand-ins for the options of
## Home Manager (`home.packages`, `xdg.configFile`, `systemd.user.services`). `tests/module-home-manager.sh` reads the values
## with `nix-instantiate --eval -A NAME` and builds the packages with `nix-build -A NAME`. Its argument `nixpkgs` is the source
## of nixpkgs (the script gets it from `nix flake prefetch nixpkgs`); `wrong` makes a configuration with a mistake, for the error.
{ nixpkgs, wrong ? "" }:

let
  pkgs = import nixpkgs { system = builtins.currentSystem; };
  lib = pkgs.lib;

  # The Kachel command of the test: it runs the binary that the test puts in KACHEL_BIN (the one of the PATH otherwise).
  standIn = pkgs.writeShellScriptBin "kachel" ''exec "''${KACHEL_BIN:-kachel}" "$@"'';

  homeOptions = { ... }: {
    options = {
      home.packages = lib.mkOption { type = lib.types.listOf lib.types.package; default = [ ]; };
      xdg.configFile = lib.mkOption { type = lib.types.attrsOf lib.types.attrs; default = { }; };
      systemd.user.services = lib.mkOption { type = lib.types.attrsOf lib.types.attrs; default = { }; };
    };
  };

  evalWith = programs: lib.evalModules {
    specialArgs = { inherit pkgs; };
    modules = [
      homeOptions
      ./home-manager.nix
      { inherit programs; }
    ];
  };

  # The configuration of the test: every setting the shell knows, with a palette file and the lock command.
  full = (evalWith {
    prompt = {
      enable = true;
      package = standIn;
      settings.look = { floating = true; corners = 12; density = "roomy"; transparency = 25; font = "DejaVu Sans"; font_size = 14; };
      palette = pkgs.writeText "palette.json" ''{"background": "#101820"}'';
      lock.enable = true;
    };
  }).config;

  # Only the package: no settings, no palette, no lock command.
  bare = (evalWith {
    prompt = { enable = true; package = standIn; };
  }).config;

  # A mistake: a name the shell does not know, or a value of the wrong type. Evaluation must stop with it.
  mistaken = (evalWith {
    prompt = {
      enable = true;
      package = standIn;
      settings.look =
        if wrong == "name" then { cornrs = 3; }
        else if wrong == "type" then { corners = "many"; }
        else { };
    };
  }).config;

  disabled = (evalWith { prompt.enable = false; }).config;
in
{
  # The unit: its start line is run by the test in a headless shell.
  unit = full.systemd.user.services.kachel;
  bareUnit = bare.systemd.user.services.kachel;

  # The defaults file and the palette file as the module installs them.
  defaultsJson = full.xdg.configFile."kachel/defaults.json".source;
  paletteFile = full.xdg.configFile."kachel/palette.json".source;
  bareFiles = builtins.attrNames bare.xdg.configFile;

  # The packages: the Kachel command, and the lock command when it is enabled.
  packageNames = map (p: p.name) full.home.packages;
  barePackageNames = map (p: p.name) bare.home.packages;
  kachelLock = lib.findFirst (p: p.name == "kachel-lock") null full.home.packages;

  # Nothing of the module is set when it is off.
  disabledServices = disabled.systemd.user.services;
  disabledFiles = disabled.xdg.configFile;
  disabledPackages = disabled.home.packages;

  # The mistake: evaluating its service fails with the message of the module system.
  mistake = builtins.attrNames mistaken.xdg.configFile;

  # The names of the look settings that the module accepts, for the test that compares them with the shell's `Own` type.
  lookNames =
    let
      settingsOptions = (evalWith { prompt.enable = false; }).options.programs.prompt.settings.type.getSubOptions [ ];
    in
    builtins.filter (n: n != "_module") (builtins.attrNames (settingsOptions.look.type.getSubOptions [ ]));

  inherit standIn;
}
