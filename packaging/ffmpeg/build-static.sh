#!/usr/bin/env bash
set -euo pipefail

# Builds a minimal static x264 + FFmpeg prefix for release Linux binaries (FFMPEG_DIR).
# Runtime only dynamically loads system libva (GPU) and libpulse (PipeWire/Pulse audio).
PREFIX="${1:-${FFMPEG_DIR:-$PWD/target/ffmpeg-static}}"
WORK="${TMPDIR:-/tmp}/hyshot-ffmpeg-build"
JOBS="${JOBS:-$(nproc)}"

X264_COMMIT="31e19f92f00c7003fa115047ce50978bc98c3a0d"
FFMPEG_TAG="n7.1.1"

if [[ -f "$PREFIX/lib/libavcodec.a" && -f "$PREFIX/lib/pkgconfig/libavcodec.pc" ]]; then
  echo "Static FFmpeg already built at $PREFIX"
  exit 0
fi

mkdir -p "$PREFIX" "$WORK"
export PKG_CONFIG_PATH="$PREFIX/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"

if [[ ! -f "$PREFIX/lib/libx264.a" ]]; then
  rm -rf "$WORK/x264"
  git clone --depth 1 https://code.videolan.org/videolan/x264.git "$WORK/x264"
  git -C "$WORK/x264" fetch --depth 1 origin "$X264_COMMIT" && git -C "$WORK/x264" checkout "$X264_COMMIT" || true
  pushd "$WORK/x264" >/dev/null
  ./configure --prefix="$PREFIX" --enable-static --disable-cli --enable-pic --disable-opencl
  make -j"$JOBS" install
  popd >/dev/null
fi

rm -rf "$WORK/ffmpeg"
git clone --depth 1 --branch "$FFMPEG_TAG" https://git.ffmpeg.org/ffmpeg.git "$WORK/ffmpeg"
pushd "$WORK/ffmpeg" >/dev/null
./configure \
  --prefix="$PREFIX" \
  --pkg-config-flags="--static" \
  --extra-cflags="-I$PREFIX/include" \
  --extra-ldflags="-L$PREFIX/lib" \
  --disable-everything \
  --disable-programs \
  --disable-doc \
  --disable-debug \
  --enable-static \
  --disable-shared \
  --enable-pic \
  --enable-gpl \
  --enable-libx264 \
  --enable-vaapi \
  --enable-encoder=libx264,h264_vaapi,aac \
  --enable-decoder=h264 \
  --enable-muxer=mp4 \
  --enable-demuxer=mov \
  --enable-protocol=file \
  --enable-indev=pulse \
  --enable-libpulse \
  --enable-filter=scale_vaapi,hwupload,format \
  --enable-swscale \
  --enable-swresample
make -j"$JOBS" install
popd >/dev/null

echo "Static FFmpeg built successfully at $PREFIX"
