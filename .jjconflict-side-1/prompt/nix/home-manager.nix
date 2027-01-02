## The Home Manager module of the prompt shell: a systemd user service for the session, the settings as a read-only
## defaults file, an optional read-only palette, and an optional command that locks with the lock screen of the shell.
## The module changes nothing the user chose: the choices stay in the files that the shell writes.
{ config, lib, pkgs, ... }:

let
  cfg = config.programs.prompt;
  json = pkgs.formats.json { };

  # The look settings, named as the shell names them (`look/look.kl`, `Own`). A value that is null is not set.
  lookOptions = {
    floating = lib.mkOption { type = lib.types.nullOr lib.types.bool; default = null; description = "Whether the panels float instead of hanging on the bar."; };
    corners = lib.mkOption { type = lib.types.nullOr lib.types.int; default = null; description = "The corner radius in px."; };
    density = lib.mkOption { type = lib.types.nullOr (lib.types.enum [ "compact" "normal" "roomy" ]); default = null; description = "The size of the rows and the gaps."; };
    transparency = lib.mkOption { type = lib.types.nullOr lib.types.int; default = null; description = "The transparency of the panels in percent."; };
    font = lib.mkOption { type = lib.types.nullOr lib.types.str; default = null; description = "The name of the font."; };
    font_size = lib.mkOption { type = lib.types.nullOr lib.types.int; default = null; description = "The font size in px."; };
    glow = lib.mkOption { type = lib.types.nullOr lib.types.int; default = null; description = "The glow around the frames in percent, 0 to 100."; };
    crt = lib.mkOption { type = lib.types.nullOr lib.types.bool; default = null; description = "Whether the CRT lines are drawn over the surfaces."; };
    drawn = lib.mkOption { type = lib.types.nullOr lib.types.bool; default = null; description = "Whether frames draw their line and titles type themselves when they open."; };
    motion = lib.mkOption { type = lib.types.nullOr (lib.types.enum [ "full" "less" "none" ]); default = null; description = "The amount of motion: full, less (fades only) or none."; };
  };

  # Only the values that are set go into the defaults file.
  setOnly = attrs: lib.filterAttrs (_: v: v != null) attrs;
  defaults = { look = setOnly cfg.settings.look; };
in
{
  options.programs.prompt = {
    enable = lib.mkEnableOption "the prompt shell of Kachel";

    package = lib.mkOption {
      type = lib.types.package;
      description = "The Kachel command (`bin/kachel`). It runs the shell, answers `kachel call` and locks the session.";
    };

    source = lib.mkOption {
      type = lib.types.path;
      default = ./..;
      defaultText = lib.literalExpression "the `prompt` folder this module is in";
      description = "The folder of the shell: its `main.kl` is run by the service, and its `lock` folder is the lock screen.";
    };

    settings = lib.mkOption {
      type = lib.types.submodule {
        options.look = lib.mkOption {
          type = lib.types.submodule { options = lookOptions; };
          default = { };
          description = "Defaults of the look. Only the names the shell knows are accepted. The user's own settings win over them.";
        };
      };
      default = { };
      description = "Defaults of the shell's settings, written read-only to `kachel/defaults.json`. The user's own settings win over them.";
    };

    palette = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = "A palette file (see `prompt/README.md`), installed read-only as `kachel/palette.json`. The user's own palette choice wins over it.";
    };

    lock.enable = lib.mkEnableOption "the command `kachel-lock`, which locks the session with the lock screen of the shell";
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ] ++ lib.optional cfg.lock.enable (
      pkgs.writeShellScriptBin "kachel-lock" ''
        exec ${cfg.package}/bin/kachel lock ${cfg.source}/lock "$@"
      ''
    );

    xdg.configFile = lib.mkMerge [
      (lib.mkIf (setOnly cfg.settings.look != { }) {
        "kachel/defaults.json".source = json.generate "kachel-defaults.json" defaults;
      })
      (lib.mkIf (cfg.palette != null) {
        "kachel/palette.json".source = cfg.palette;
      })
    ];

    systemd.user.services.kachel = {
      Unit = {
        Description = "Kachel desktop shell";
        PartOf = [ "graphical-session.target" ];
        After = [ "graphical-session.target" ];
        # At most five starts in a minute. The limit is checked by systemd, not by the shell.
        StartLimitIntervalSec = 60;
        StartLimitBurst = 5;
      };
      Service = {
        ExecStart = "${cfg.package}/bin/kachel run --no-reload ${cfg.source}";
        # A crash (a signal or an error exit) starts the shell again after one second; a clean end does not.
        Restart = "on-failure";
        RestartSec = 1;
      };
      Install.WantedBy = [ "graphical-session.target" ];
    };
  };
}
