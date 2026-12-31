{
  description = "PengVIn: the title on Linux over patched RADV";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
    }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };
      inherit (pkgs) lib;

      # The one toolchain pin is rust-toolchain.toml.
      rust = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
      rustPlatform = pkgs.makeRustPlatform {
        cargo = rust;
        rustc = rust;
      };

      cargoDeps = rustPlatform.importCargoLock { lockFile = ./Cargo.lock; };
      experimentRust = pkgs.symlinkJoin {
        name = "pengvin-rust";
        paths = [ rust ];
        postBuild = ''
          mkdir -p $out/etc/pengvin
          substitute ${cargoDeps}/.cargo/config.toml $out/etc/pengvin/cargo.toml \
            --replace-fail '"cargo-vendor-dir"' '"${cargoDeps}"'
        '';
      };

      # What `pengvin setup` builds patched RADV and NVK against (apps/pengvin/src/setup/mesa.rs).
      # libxrender is here for its header: Xrandr.h includes it and xrandr.pc does not name it.
      mesaLibs = with pkgs; [
        elfutils
        expat
        libdrm
        libx11
        libxau
        libxcb
        libxdmcp
        libxext
        libxrandr
        libxrender
        libxshmfence
        systemd
        wayland
        wayland-protocols
        wayland-scanner
        xorgproto
        zlib
        zstd
      ];

      # What only the build of NVK's shader compiler needs, on top of mesaLibs. NVK itself loads none of it.
      nvkLibs = with pkgs; [
        llvmPackages.libclang
        llvmPackages.llvm
        spirv-llvm-translator
        spirv-tools
      ];

      # What `pengvin setup` builds AMD Ray Regeneration's denoiser against (apps/pengvin/src/setup/rr.rs).
      rrLibs = with pkgs; [
        vulkan-headers
        vulkan-loader
      ];

      # Mesa looks for Clang in the library directory llvm-config names. nixpkgs keeps the two apart.
      llvmAndClang = pkgs.symlinkJoin {
        name = "llvm-and-clang";
        paths = map lib.getLib [
          pkgs.llvmPackages.llvm
          pkgs.llvmPackages.libclang
        ];
      };
      llvmConfig = pkgs.writeShellScriptBin "llvm-config" ''
        [ "$*" = --libdir ] && exec echo ${llvmAndClang}/lib
        exec ${lib.getDev pkgs.llvmPackages.llvm}/bin/llvm-config "$@"
      '';

      nvkTools = [
        llvmConfig
        pkgs.rust-bindgen
        pkgs.rust-cbindgen
      ];

      # DLSS setup needs NumPy even when the host already has python3 on PATH.
      pythonWithNumpy = pkgs.python3.withPackages (ps: [ ps.numpy ]);

      # What `pengvin setup` and `pengvin run` start by name.
      runtimeTools = with pkgs; [
        experimentRust
        _7zz
        bash
        binutils
        bison
        bubblewrap
        cmake
        coreutils
        curl
        flex
        gcc
        git
        glslang
        gnumake
        gnutar
        gzip
        ninja
        patch
        pkg-config
        systemd
        unzip
        wayland-scanner
      ];

      # What is opened by name at run time: the Vulkan loader, the window system and the audio sinks.
      runLibs = with pkgs; [
        alsa-lib
        dbus
        fontconfig
        libglvnd
        libopus
        libpulseaudio
        libx11
        libxcb
        libxcursor
        libxi
        libxkbcommon
        libxrandr
        pipewire
        vulkan-loader
        wayland
      ];

      # A driver built by `pengvin setup` gets this runpath, so it loads without LD_LIBRARY_PATH.
      mesaRunpath = "-Wl,-rpath,${lib.makeLibraryPath mesaLibs}";

      pkgConfigPath =
        libs:
        lib.concatMapStringsSep ":" (dir: lib.makeSearchPathOutput "dev" dir libs) [
          "lib/pkgconfig"
          "share/pkgconfig"
        ];

      # pengvin-kernel's build.rs runs `clang -target bpf`, which nixpkgs' wrapped clang cannot do.
      bpfClang = pkgs.writeShellScriptBin "clang" ''
        exec ${pkgs.llvmPackages.clang-unwrapped}/bin/clang \
          -resource-dir ${pkgs.llvmPackages.clang}/resource-root \
          -idirafter ${pkgs.libbpf}/include \
          -idirafter ${pkgs.linuxHeaders}/include \
          "$@"
      '';

      pengvin = rustPlatform.buildRustPackage {
        pname = "pengvin";
        version = (lib.importTOML ./Cargo.toml).workspace.package.version;
        src = self;
        inherit cargoDeps;

        # A flake's source has no .git to read the commit from.
        postPatch = lib.optionalString (self ? rev) "printf %s ${self.rev} > .snapshot";

        cargoBuildFlags = [
          "-p"
          "pengvin"
          "--no-default-features"
          "--features"
          "launcher"
        ];
        doCheck = false;

        # .cargo/config.toml asks for target-cpu=native, which would tie the package to the
        # machine that built it. The released package uses x86-64-v3.
        env.RUSTFLAGS = "-C target-cpu=x86-64-v3";

        buildInputs = with pkgs; [
          sqlite
          zstd
        ];

        nativeBuildInputs = with pkgs; [
          git
          glslang
          makeWrapper
          pkg-config
        ];

        postInstall = ''
          wrapProgram $out/bin/pengvin \
            --prefix PATH : ${pythonWithNumpy}/bin \
            --suffix PATH : ${lib.makeBinPath runtimeTools} \
            --suffix PKG_CONFIG_PATH : ${pkgConfigPath (mesaLibs ++ rrLibs)} \
            --suffix CPATH : ${lib.makeSearchPathOutput "dev" "include" (mesaLibs ++ rrLibs)} \
            --suffix LIBRARY_PATH : ${lib.makeLibraryPath (mesaLibs ++ rrLibs)} \
            --suffix CMAKE_PREFIX_PATH : ${lib.concatMapStringsSep ":" toString rrLibs} \
            --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath runLibs} \
            --prefix LDFLAGS " " "${mesaRunpath}"
        '';

        meta = {
          description = "PengVIn runner";
          license = lib.licenses.gpl3Plus;
          mainProgram = "pengvin";
          platforms = [ system ];
        };
      };

      # NVK's build tools would nearly double the package, so they are only here.
      nvk =
        pkgs.runCommand "pengvin-nvk-${pengvin.version}"
          {
            nativeBuildInputs = [ pkgs.makeWrapper ];
            meta = pengvin.meta // {
              description = "PengVIn runner for NVIDIA cards";
            };
          }
          ''
            makeWrapper ${lib.getExe pengvin} $out/bin/pengvin \
              --prefix PATH : ${lib.makeBinPath nvkTools} \
              --suffix PKG_CONFIG_PATH : ${pkgConfigPath nvkLibs} \
              --suffix CPATH : ${lib.makeSearchPathOutput "dev" "include" nvkLibs}
          '';
    in
    {
      packages.${system} = {
        default = pengvin;
        inherit pengvin nvk;
        appimage = import ./nix/appimage.nix {
          inherit pkgs cargoDeps rustPlatform;
          source = self;
        };
      };

      devShells.${system}.default = pkgs.mkShell {
        packages = [
          bpfClang
          pythonWithNumpy
        ]
        ++ runtimeTools
        ++ nvkTools
        ++ [ pkgs.spirv-tools ];
        buildInputs = mesaLibs ++ nvkLibs ++ rrLibs ++ [ pkgs.libbpf ];

        shellHook = ''
          export LDFLAGS="${mesaRunpath}''${LDFLAGS:+ $LDFLAGS}"
          export LD_LIBRARY_PATH="${lib.makeLibraryPath runLibs}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
        '';
      };

      formatter.${system} = pkgs.nixfmt;
    };
}
