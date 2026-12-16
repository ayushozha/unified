{
  lib,
  stdenv,
  fetchurl,
  writeShellApplication,
  nix,
  gnugrep,
  gnused,
  findutils,
}: let
  v8Version = "15.9.111.2";

  v8Hashes = {
    "v8-linux-amd64.tar.xz" = "sha256-MlwZFCekjsbZiIRwIc6I8zy8R1GXEuJIvYhsgfAslwU=";
    "v8-darwin-aarch64.tar.xz" = "sha256-jvgKZmUFimt6bVFW8+4hpUoTn8RZvZwZI174w/0Eiog=";
  };

  # The release has no musl archive: musl gets the error, not the glibc build.
  assetName =
    if stdenv.hostPlatform.isLinux && stdenv.hostPlatform.isx86_64 && !stdenv.hostPlatform.isMusl
    then "v8-linux-amd64.tar.xz"
    else if stdenv.hostPlatform.isDarwin && stdenv.hostPlatform.isAarch64
    then "v8-darwin-aarch64.tar.xz"
    else throw "V8 prebuilt is not available for ${stdenv.hostPlatform.config}";
in
  stdenv.mkDerivation {
    name = "wasmer-v8-prebuilt-${v8Version}";
    src = fetchurl {
      url = "https://github.com/wasmerio/v8-custom-builds/releases/download/${v8Version}/${assetName}";
      hash = v8Hashes.${assetName};
    };
    sourceRoot = ".";
    dontBuild = true;
    installPhase = ''
      cp -r . $out
    '';
    passthru.updateScript = writeShellApplication {
      name = "update-wasmer-v8";
      runtimeInputs = [nix gnugrep gnused findutils];
      text = builtins.readFile ./update-v8.sh;
    };

    meta.sourceProvenance = [lib.sourceTypes.binaryNativeCode];
  }
