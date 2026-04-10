{
  description = "rust dev shell with naersk";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    naersk.url = "github:nix-community/naersk";
  };

  outputs = {
    self,
    nixpkgs,
    naersk,
  }: let
    system = "x86_64-linux";
    pkgs = nixpkgs.legacyPackages.${system};

    naersk' = pkgs.callPackage naersk {};

    rustTools = with pkgs; [
      rustc
      cargo
      rustfmt
      rust-analyzer
      clippy
      cargo-edit
      cargo-watch
    ];
  in {
    devShells.${system}.default = pkgs.mkShell {
      nativeBuildInputs = rustTools;
    };

    packages.${system}.default = naersk'.buildPackage {
      src = ./.;
    };
  };
}
