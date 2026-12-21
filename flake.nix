{
  description = "Natalie - a Ruby compiler";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/0bb8272318b4ca41bf0edc6224df3e3e3046b70d";

    # Used by shell.nix for plain `nix-shell` support on stable Nix.
    flake-compat = {
      url = "github:edolstra/flake-compat";
      flake = false;
    };

    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, flake-utils, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };
      in {
        devShells.default = pkgs.mkShell {
          packages = with pkgs; [
            autoconf
            automake
            cacert
            ccache
            clang-tools
            git
            gnumake
            libtool
            libffi
            libyaml
            openssl
            pkg-config
            ruby_4_0
            rubyPackages_4_0.syntax_tree
            rustc
            rustfmt
            stdenv.cc
            zlib
          ] ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
            llvmPackages.clang
            patchelf
            valgrind
          ];

          shellHook = ''
            export GEM_HOME="$PWD/.gem"
            export GEM_PATH="$GEM_HOME:${pkgs.ruby_4_0}/${pkgs.ruby_4_0.gemPath}"
            export PATH="$GEM_HOME/bin:$PATH"
          '';

          # The pinned Syntax Tree. rake format and the pre-commit check use this
          # rather than `stree` on PATH, which may be an older gem install in $GEM_HOME/bin.
          NAT_STREE = "${pkgs.rubyPackages_4_0.syntax_tree}/bin/stree";
          SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
          NAT_LLVM_LIBRARY = "${pkgs.llvmPackages.llvm.lib}/lib/libLLVM${pkgs.stdenv.hostPlatform.extensions.sharedLibrary}";
          # The ffi-clang gem that ext/tm's doc-comment tests use loads this.
          LIBCLANG = "${pkgs.llvmPackages.libclang.lib}/lib/libclang${pkgs.stdenv.hostPlatform.extensions.sharedLibrary}";
        };
      });
}
