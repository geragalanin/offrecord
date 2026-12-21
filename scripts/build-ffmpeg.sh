#!/usr/bin/env bash
# Builds the ffmpeg and ffprobe that Offrecord brings along on macOS and
# Windows, from sources pinned here by version and SHA-256, and puts them
# where Tauri's bundler expects them:
# apps/desktop/src-tauri/binaries/<name>-<target>[.exe].
#
# Usage: scripts/build-ffmpeg.sh <target>          build (or keep what is built)
#        scripts/build-ffmpeg.sh sources <file>    pack the sources (.tar)
#
#   universal-apple-darwin    on a Mac: Apple silicon and Intel, macOS 13+
#   aarch64-apple-darwin,     one of the two (for a test build on this Mac)
#   x86_64-apple-darwin
#   x86_64-pc-windows-msvc    on Linux (or WSL), with MinGW-w64:
#                             sudo apt install gcc-mingw-w64-x86-64
#
# Why this build and not a ready-made one, and what it can do:
# docs/ARCHITECTURE.md, "ffmpeg". It stays under the LGPL: no --enable-gpl,
# no x264. The license asks us to offer the sources next to the app, so each
# release carries the file that `sources` writes. Development builds don't
# need any of this: they use the ffmpeg on PATH.
#
# Needs python3 (for Meson, which builds dav1d) and a C compiler. Everything
# is kept in target/ffmpeg/; a target is built again when this file changes.
set -euo pipefail

ffmpeg_version=9.1
ffmpeg_sha256=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
opus_version=1.6.1
opus_sha256=6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1
# ffmpeg's own AV1 decoder only drives video hardware, which few computers
# have for AV1.
dav1d_version=1.5.5
dav1d_sha256=ca96b1d0ba3f01f55de7231d775892b64994ba061aaeeaaa4f662a390b3abf9e
# Assembles the x86 code of ffmpeg and dav1d; not part of the result.
nasm_version=3.02
nasm_sha256=87336eba53b4acfe917424ab5d500d2b0054d9f5148d35c2273ccf2cfb712f0d

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$root/target/ffmpeg"
bin_dir="$root/apps/desktop/src-tauri/binaries"

fail() {
  echo "error: $*" >&2
  exit 1
}

join() {
  local IFS=,
  echo "$*"
}

# What the app reads: the import formats (MEDIA_EXTENSIONS in import.rs) and
# what is usually inside them, its own recordings and Chrome's. Everything
# else stays out: hundreds of decoders for game and broadcast formats would
# only make the download larger and give a crafted file more code to attack.
demuxers=(
  mov matroska avi asf flv mpegts mpegps ogg mp3 aac flac wav w64 aiff caf amr ac3 eac3
  concat pcm_f32le rawvideo
)
decoders=(
  aac aac_latm alac mp1float mp2float mp3float opus libopus vorbis flac speex
  ac3 eac3 dca truehd mlp amrnb amrwb gsm gsm_ms ilbc evrc qcelp g723_1 g729 nellymoser truespeech
  wmav1 wmav2 wmapro wmalossless wmavoice
  adpcm_ms adpcm_ima_wav adpcm_ima_qt adpcm_g722 adpcm_g726 adpcm_g726le adpcm_swf adpcm_yamaha 'pcm_*'
  h264 hevc vp8 vp9 libdav1d mpeg4 msmpeg4v1 msmpeg4v2 msmpeg4v3 mpeg1video mpeg2video
  h261 h263 h263i h263p flv wmv1 wmv2 wmv3 vc1 mss1 mss2 mts2 theora vp6 vp6a vp6f
  mjpeg mjpegb dvvideo prores dnxhd svq1 svq3 cinepak indeo3 indeo4 indeo5
  huffyuv ffvhuff ffv1 utvideo lagarith magicyuv fraps msvideo1 msrle qtrle rpza smc rawvideo
  wrapped_avframe # what testsrc below hands over
)
# Finds the packets in streams that come without them, and what is in them.
parsers=(
  aac aac_latm ac3 amr av1 dca flac g723_1 g729 gsm mlp mpegaudio opus vorbis
  h261 h263 h264 hevc mjpeg mpeg4video mpegvideo vc1 vp3 vp8 vp9
)
# What the app writes: MP4 and M4A, WebM and Matroska, Opus in Ogg, JPEG
# frames, raw samples for the loudness (f32le), the picture headers that
# convert.rs compares (data), and nothing when it tries an encoder (null).
muxers=(mp4 ipod matroska webm ogg opus image2 pcm_f32le data null)
encoders=(aac libopus mjpeg pcm_f32le)
# The headers again: filter_units reads them only with the two *_metadata.
bsfs=(h264_mp4toannexb hevc_mp4toannexb filter_units h264_metadata hevc_metadata)
# testsrc makes the pictures an encoder is tried with. configure adds the
# filters, bitstream filters and parsers that ffmpeg puts in by itself.
filters=(aresample pan scale testsrc)

configure_flags=(
  --disable-everything --disable-autodetect --disable-network
  --disable-doc --disable-debug --disable-ffplay
  --enable-libopus --enable-libdav1d
  "--enable-protocol=file,pipe" --enable-indev=lavfi
  "--enable-demuxer=$(join "${demuxers[@]}")"
  "--enable-decoder=$(join "${decoders[@]}")"
  "--enable-parser=$(join "${parsers[@]}")"
  "--enable-muxer=$(join "${muxers[@]}")"
  "--enable-encoder=$(join "${encoders[@]}")"
  "--enable-bsf=$(join "${bsfs[@]}")"
  "--enable-filter=$(join "${filters[@]}")"
)

# SHA-256 of a file, on Macs and Linux.
sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

# fetch <url> <sha256>: into target/ffmpeg/downloads, checked every time.
fetch() {
  local file="$work/downloads/${1##*/}"
  mkdir -p "$work/downloads"
  if [[ ! -f "$file" ]] || [[ "$(sha256 "$file")" != "$2" ]]; then
    curl -fsSL --retry 3 --retry-all-errors -o "$file.part" "$1"
    [[ "$(sha256 "$file.part")" == "$2" ]] || fail "${1##*/} does not match its pinned SHA-256."
    mv "$file.part" "$file"
  fi
}

download() {
  fetch "https://ffmpeg.org/releases/ffmpeg-$ffmpeg_version.tar.xz" "$ffmpeg_sha256" &
  local pids=($!)
  fetch "https://downloads.xiph.org/releases/opus/opus-$opus_version.tar.gz" "$opus_sha256" &
  pids+=($!)
  fetch "https://downloads.videolan.org/pub/videolan/dav1d/$dav1d_version/dav1d-$dav1d_version.tar.xz" \
    "$dav1d_sha256" &
  pids+=($!)
  fetch "https://www.nasm.us/pub/nasm/releasebuilds/$nasm_version/nasm-$nasm_version.tar.xz" "$nasm_sha256" &
  pids+=($!)
  local pid
  for pid in "${pids[@]}"; do wait "$pid"; done
}

# run <log> <command>...: quiet unless it fails.
run() {
  local log="$1"
  shift
  "$@" >>"$log" 2>&1 || {
    tail -n 40 "$log" >&2
    fail "'$1' failed (all of it: $log)."
  }
}

# Meson and Ninja in a Python environment of their own, pinned with hashes.
# Wheels only: installing runs none of the packages' code.
ensure_meson() {
  meson_env="$work/meson"
  local pins="$work/meson.txt"
  cat >"$pins" <<'PINS'
meson==1.13.0 --hash=sha256:7a0a42fbad2c72b18cfb78c6149e2005a8c425081380f7c6efdfd724afa389e2
ninja==1.13.2 --hash=sha256:fd82e26c0706ad4ab88e5fdd26f3fab0a987a90f810160f6c322e752c6af298b --hash=sha256:65a24341b5ac09fcadcc37082660be40a94174e51a937fabf6e2cae26225fa2c --hash=sha256:d775a5e43e9088f507a6250d57fcf5678eb31268c545feb5064ffeee33735622
PINS
  if cmp -s "$pins" "$meson_env/.pins" && "$meson_env/bin/meson" --version >/dev/null 2>&1; then
    return 0
  fi
  rm -rf "$meson_env"
  python3 -m venv "$meson_env"
  "$meson_env/bin/pip" install --quiet --disable-pip-version-check --only-binary=:all: \
    --require-hashes -r "$pins"
  cp "$pins" "$meson_env/.pins"
}

ensure_nasm() {
  nasm="$work/nasm-$nasm_version/nasm"
  [[ ! -x "$nasm" ]] || return 0
  rm -rf "$work/nasm-$nasm_version"
  tar -xf "$work/downloads/nasm-$nasm_version.tar.xz" -C "$work"
  (
    cd "$work/nasm-$nasm_version"
    : >build.log
    run build.log ./configure
    run build.log make -j"$jobs" nasm
  )
}

# ffmpeg's configure asks pkg-config about the two libraries, which Macs
# don't have and which on Linux would look at the system's: this one knows
# only what was built here.
write_pkg_config() {
  cat >"$1" <<EOF
#!/bin/sh
name=""
for arg; do
  case "\$arg" in
    opus*) name=opus include="$2/include/opus" version=$opus_version ;;
    dav1d*) name=dav1d include="$2/include" version=$dav1d_version ;;
    --version) echo 0.29; exit ;;
    --*) ask="\$arg" ;;
  esac
done
[ -n "\$name" ] || exit 1
case "\$ask" in
  --cflags*) echo "-I\$include" ;;
  --libs*) echo "-L$2/lib -l\$name -lm" ;;
  --modversion) echo "\$version" ;;
  --variable=includedir) echo "\$include" ;;
esac
# Asked with "--exists --print-errors", it only has to succeed.
exit 0
EOF
  chmod +x "$1"
}

# Compiler flags as a list for Meson: "a b" -> 'a', 'b',
quoted() {
  local flag flags
  read -ra flags <<<"$1"
  for flag in "${flags[@]}"; do printf "'%s', " "$flag"; done
}

# has <kind> <name>...: configure drops a name it doesn't know, or one whose
# dependency is missing, without failing.
has() {
  local kind="$1" name
  shift
  for name; do
    [[ "$name" != *'*'* ]] || continue
    grep -q "^#define CONFIG_$(tr '[:lower:]' '[:upper:]' <<<"${name}_$kind") 1\$" config_components.h ||
      fail "this ffmpeg has no $kind '$name'."
  done
}

# The license configure reports knows only what --enable-gpl adds, not what a
# file says about itself.
only_lgpl() {
  local source marked
  # The source of every object that was compiled. xargs and grep report what
  # they don't find as failures.
  marked="$(find libav* libsw* fftools compat -name '*.o' | while read -r source; do
    for ext in c S asm m; do
      [[ ! -f "${source%o}$ext" ]] || echo "${source%o}$ext"
    done
  done | xargs grep -l "GNU General Public License" || true)"
  # It is there in every version: without it, nothing was looked at.
  [[ "$marked" == *fftools/opt_common.c* ]] || fail "couldn't read the licenses of the sources."
  while read -r source; do
    case "$source" in
      # Prints the texts of the licenses.
      fftools/opt_common.c) ;;
      # Marked GPL by mistake in 9.1. Their authors corrected that right
      # after, with no other change: commits 2f2d6f21eb19 and 6fa44faf5d61.
      libavutil/aarch64/crc.S) ;;
      libavcodec/aarch64/ac3dsp_neon.S | libavcodec/aarch64/ac3dsp_init_aarch64.c) ;;
      *) fail "$source is under the GPL." ;;
    esac
  done <<<"$marked"
}

# build_one <target>: ffmpeg and ffprobe for one architecture, in
# target/ffmpeg/<target>/.
build_one() {
  local target="$1" dir="$work/$1"
  local prefix="$dir/deps" log="$dir/build.log"
  rm -rf "$dir"
  mkdir -p "$dir/src" "$prefix"
  : >"$log"
  # Each target unpacks its own copy: two are built at the same time.
  local archive
  for archive in "ffmpeg-$ffmpeg_version.tar.xz" "opus-$opus_version.tar.gz" "dav1d-$dav1d_version.tar.xz"; do
    tar -xf "$work/downloads/$archive" -C "$dir/src"
  done
  # Both by name, through PATH: ffmpeg carries its configure line, and the
  # folders of this computer have no place in it.
  mkdir "$dir/tools"
  write_pkg_config "$dir/tools/pkg-config" "$prefix"
  ln -s "$nasm" "$dir/tools/nasm"

  local cc cflags ldflags host cpu system h264 cross="" ext="" flags=()
  case "$target" in
    *-apple-darwin)
      cpu="${target%%-*}"
      local arch="$cpu"
      [[ "$cpu" != aarch64 ]] || arch=arm64
      cc=clang system=darwin host="$target" h264=h264_videotoolbox
      cflags="-O2 -arch $arch -mmacosx-version-min=13.0"
      ldflags="-arch $arch -mmacosx-version-min=13.0"
      flags=(--arch="$arch" --target-os=darwin --enable-cross-compile --cc=clang
        --enable-videotoolbox --enable-encoder="$h264"
        --extra-ldflags="$ldflags -Wl,-dead_strip")
      ;;
    x86_64-pc-windows-msvc)
      cpu=x86_64 system=windows ext=.exe h264=h264_mf
      host=x86_64-w64-mingw32 cross="$host-"
      # Windows' own threads and a static runtime: no DLLs come along. The
      # stack protector is on by itself in Apple's compiler, not in this one.
      cc="${cross}gcc" cflags="-O2 -fstack-protector-strong"
      ldflags="-static -fstack-protector-strong"
      flags=(--arch=x86_64 --target-os=mingw32 --enable-cross-compile --cross-prefix="$cross"
        --disable-pthreads --enable-w32threads
        --enable-mediafoundation --enable-encoder="$h264"
        --extra-ldflags="$ldflags")
      ;;
    *) fail "ffmpeg is not built for $target." ;;
  esac

  (
    cd "$dir/src/opus-$opus_version"
    run "$log" ./configure --host="$host" --prefix="$prefix" --disable-shared --enable-static \
      --disable-doc --disable-extra-programs \
      CC="$cc" CFLAGS="$cflags" LDFLAGS="$ldflags"
    run "$log" make -j"$jobs" install
  )

  cat >"$dir/cross.ini" <<EOF
[binaries]
c = '$cc'
ar = '${cross}ar'
strip = '${cross}strip'
nasm = '$nasm'
[built-in options]
c_args = [$(quoted "$cflags")]
c_link_args = [$(quoted "$ldflags")]
[host_machine]
system = '$system'
cpu_family = '$cpu'
cpu = '$cpu'
endian = 'little'
EOF
  # Meson looks for Ninja on PATH.
  PATH="$meson_env/bin:$PATH" run "$log" meson setup "$dir/dav1d" "$dir/src/dav1d-$dav1d_version" \
    --cross-file "$dir/cross.ini" --prefix="$prefix" --libdir=lib --buildtype=release \
    --default-library=static -Denable_tools=false -Denable_tests=false
  run "$log" "$meson_env/bin/ninja" -C "$dir/dav1d" -j"$jobs" install

  (
    cd "$dir/src/ffmpeg-$ffmpeg_version"
    PATH="$dir/tools:$PATH" run "$log" ./configure "${configure_flags[@]}" "${flags[@]}" --extra-cflags="$cflags" \
      --x86asmexe=nasm --pkg-config=pkg-config
    has demuxer "${demuxers[@]}"
    has decoder "${decoders[@]}"
    has parser "${parsers[@]}"
    has muxer "${muxers[@]}"
    has encoder "${encoders[@]}" "$h264"
    has bsf "${bsfs[@]}"
    has filter "${filters[@]}"
    PATH="$dir/tools:$PATH" run "$log" make -j"$jobs" "ffmpeg$ext" "ffprobe$ext"
    grep -q '^#define FFMPEG_LICENSE "LGPL version 2.1 or later"$' config.h ||
      fail "this ffmpeg is not under the LGPL 2.1."
    only_lgpl
    cp "ffmpeg$ext" "ffprobe$ext" "$dir/"
  )
  # Half a gigabyte of objects and sources.
  rm -rf "$dir/src" "$dir/dav1d"
  sha256 "${BASH_SOURCE[0]}" >"$dir/built-with"
}

is_built() {
  [[ "$(cat "$work/$1/built-with" 2>/dev/null)" == "$(sha256 "${BASH_SOURCE[0]}")" ]]
}

pack_sources() {
  local out="$1" name="ffmpeg-sources"
  download
  rm -rf "${work:?}/$name"
  mkdir -p "$work/$name" "$(dirname "$out")"
  cp "$work/downloads/ffmpeg-$ffmpeg_version.tar.xz" "$work/downloads/opus-$opus_version.tar.gz" \
    "$work/downloads/dav1d-$dav1d_version.tar.xz" "${BASH_SOURCE[0]}" "$work/$name/"
  cat >"$work/$name/README.txt" <<EOF
The sources of the ffmpeg and ffprobe that come with Offrecord for macOS and
Windows: FFmpeg $ffmpeg_version (LGPL 2.1 or later), libopus $opus_version and dav1d $dav1d_version
(both BSD), unchanged, and build-ffmpeg.sh, the script that configures and
builds them (scripts/build-ffmpeg.sh in https://github.com/geragalanin/offrecord).
EOF
  tar -cf "$out" -C "$work" "$name"
  rm -rf "${work:?}/$name"
}

target="${1:-}"
case "$target" in
  sources)
    [[ -n "${2:-}" ]] || fail "give the file to write."
    pack_sources "$2"
    exit 0
    ;;
  universal-apple-darwin) targets=(aarch64-apple-darwin x86_64-apple-darwin) ;;
  aarch64-apple-darwin | x86_64-apple-darwin | x86_64-pc-windows-msvc) targets=("$target") ;;
  *) fail "usage: scripts/build-ffmpeg.sh <target> | sources <file>" ;;
esac
cores="$(getconf _NPROCESSORS_ONLN)"
wanted=()
for one in "${targets[@]}"; do
  is_built "$one" || wanted+=("$one")
done
if [[ ${#wanted[@]} -gt 0 ]]; then
  case "$target" in
    *-apple-darwin) [[ "$(uname)" == Darwin ]] || fail "ffmpeg for macOS is built on a Mac." ;;
    *)
      command -v x86_64-w64-mingw32-gcc >/dev/null ||
        fail "MinGW-w64 is not installed (see the top of this file)."
      ;;
  esac
  jobs="$cores"
  download
  ensure_meson
  ensure_nasm
  # Two architectures at once share the cores: configure is slow and uses one.
  jobs=$(((cores + ${#wanted[@]} - 1) / ${#wanted[@]}))
  builds=()
  for one in "${wanted[@]}"; do
    build_one "$one" &
    builds+=($!)
  done
  for build in "${builds[@]}"; do wait "$build"; done
fi

mkdir -p "$bin_dir"
ext=""
[[ "$target" != *windows* ]] || ext=.exe
for name in ffmpeg ffprobe; do
  for one in "${targets[@]}"; do
    cp "$work/$one/$name$ext" "$bin_dir/$name-$one$ext"
  done
  if [[ "$target" == universal-apple-darwin ]]; then
    lipo -create -output "$bin_dir/$name-$target" \
      "$bin_dir/$name-aarch64-apple-darwin" "$bin_dir/$name-x86_64-apple-darwin"
  fi
done
echo "ffmpeg $ffmpeg_version ready for $target"
