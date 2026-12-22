/**
 * The name shown for a codec id as the sidecar reports it (`ContainerModel::codec`: "av1",
 * "avc", ...). Unknown ids are shown upper-cased as they are.
 */
const CODEC_NAMES: Record<string, string> = {
  av1: "AV1",
  avc: "H.264/AVC",
  h264: "H.264/AVC",
  hevc: "H.265/HEVC",
  h265: "H.265/HEVC",
  vvc: "H.266/VVC",
  h266: "H.266/VVC",
  vp9: "VP9",
};

export function codecDisplayName(codec: string): string {
  return CODEC_NAMES[codec.trim().toLowerCase()] ?? codec.toUpperCase();
}
