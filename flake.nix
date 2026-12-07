{
  description = "Development shell for reedline, with the tools its CI runs";

  inputs.nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";

  outputs =
    { nixpkgs, ... }:
    let
      forEachSystem =
        f:
        nixpkgs.lib.genAttrs [
          "x86_64-linux"
          "aarch64-linux"
          "x86_64-darwin"
          "aarch64-darwin"
        ] (system: f nixpkgs.legacyPackages.${system});
    in
    {
      formatter = forEachSystem (pkgs: pkgs.nixfmt-tree);

      devShells = forEachSystem (pkgs: {
        # CI builds with plain stable and the repo pins no toolchain, so
        # nixpkgs' rustc stands in for it. Next to it: what the CI jobs
        # call (nextest, cargo-audit, typos), sqlite and pkg-config for the
        # `sqlite-dynlib` feature, and tmux to run the examples in a
        # terminal whose size and contents a test can set and read back.
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            rustfmt
            clippy
            rust-analyzer
            cargo-nextest
            cargo-audit
            typos
            tmux
            pkg-config
            sqlite
          ];
          env.RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
        };
      });
    };
}
