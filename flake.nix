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
            libxml2
            llvmPackages.llvm.dev
            openssl
            pkg-config
            ruby_4_0
            rubyPackages_4_0.ffi
            rubyPackages_4_0.syntax_tree
            rustc
            rustfmt
            stdenv.cc
            xz
            zlib
          ] ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
            llvmPackages.clang
            patchelf
            valgrind
          ];

          # Keep the host Ruby's gems out of Natalie's search path.
          shellHook = ''
            unset GEM_PATH
          '';

          # The pinned Syntax Tree. rake format and the pre-commit check use this
          # rather than `stree` on PATH, which may be an older installation.
          NAT_STREE = "${pkgs.rubyPackages_4_0.syntax_tree}/bin/stree";
          SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
          NAT_LLVM_LIBRARY = "${pkgs.llvmPackages.llvm.lib}/lib/libLLVM${pkgs.stdenv.hostPlatform.extensions.sharedLibrary}";
          NAT_STATIC_LIBC_DIR = pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux "${pkgs.glibc.static}/lib";
          NAT_STATIC_LIBDIRS = pkgs.lib.makeLibraryPath (with pkgs; [
            (openssl.override { static = true; })
            (libffi.overrideAttrs { dontDisableStatic = true; })
            (libyaml.overrideAttrs { dontDisableStatic = true; })
          ]);
          # Native inputs for the host linker when packaging outside the Nix ABI.
          NAT_PACKAGE_LIBDIRS = pkgs.lib.makeLibraryPath (with pkgs; [
            stdenv.cc.cc.lib libffi libyaml openssl zlib libxml2
          ]);
          # The ffi-clang gem that ext/tm's doc-comment tests use loads this.
          LIBCLANG = "${pkgs.llvmPackages.libclang.lib}/lib/libclang${pkgs.stdenv.hostPlatform.extensions.sharedLibrary}";
        };
      });
}
