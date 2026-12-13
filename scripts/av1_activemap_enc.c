// Encode a y4m (4:2:0, 8-bit) to AV1 IVF with libaom in real-time mode, cyclic-refresh
// adaptive quantization (aq-mode 3) and an active map: one fixed 3x4 window of 16x16 regions is
// marked inactive from the second frame on. libaom codes the inactive blocks in segment 7 with
// SEG_LVL_SKIP, so the stream has SegIdPreSkip, skip-segment blocks and (cyclic refresh) frames
// with segmentation_temporal_update = 1 -- what aomenc's command line cannot ask for.
// usage: av1_activemap_enc in.y4m out.ivf frames target_kbps cpu_used
#include <aom/aom_encoder.h>
#include <aom/aomcx.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void put16(FILE *f, int v) { fputc(v & 255, f); fputc((v >> 8) & 255, f); }
static void put32(FILE *f, unsigned v) { put16(f, v & 0xffff); put16(f, v >> 16); }

int main(int argc, char **argv) {
  if (argc != 6) {
    fprintf(stderr, "usage: %s in.y4m out.ivf frames target_kbps cpu_used\n", argv[0]);
    return 2;
  }
  FILE *in = fopen(argv[1], "rb");
  FILE *out = fopen(argv[2], "wb");
  if (!in || !out) return 3;
  const int frames = atoi(argv[3]);
  char line[256];
  if (!fgets(line, sizeof line, in)) return 3;
  const char *wp = strstr(line, " W"), *hp = strstr(line, " H");
  if (!wp || !hp) return 3;
  const int w = atoi(wp + 2), h = atoi(hp + 2);

  aom_codec_iface_t *iface = aom_codec_av1_cx();
  aom_codec_enc_cfg_t cfg;
  aom_codec_enc_config_default(iface, &cfg, AOM_USAGE_REALTIME);
  cfg.g_w = w;
  cfg.g_h = h;
  cfg.g_timebase.num = 1;
  cfg.g_timebase.den = 30;
  cfg.rc_end_usage = AOM_CBR;
  cfg.rc_target_bitrate = atoi(argv[4]);
  cfg.g_lag_in_frames = 0;
  cfg.g_threads = 1;
  aom_codec_ctx_t ctx;
  if (aom_codec_enc_init(&ctx, iface, &cfg, 0)) return 4;
  aom_codec_control(&ctx, AOME_SET_CPUUSED, atoi(argv[5]));
  aom_codec_control(&ctx, AV1E_SET_AQ_MODE, 3);

  fwrite("DKIF", 1, 4, out);
  put16(out, 0);
  put16(out, 32);
  fwrite("AV01", 1, 4, out);
  put16(out, w);
  put16(out, h);
  put32(out, 30);
  put32(out, 1);
  put32(out, frames);
  put32(out, 0);

  aom_image_t img;
  aom_img_alloc(&img, AOM_IMG_FMT_I420, w, h, 1);
  const int rows16 = (h + 15) / 16, cols16 = (w + 15) / 16;
  unsigned char *active = malloc((size_t)rows16 * (size_t)cols16);
  if (!active) return 8;
  for (int r = 0; r < rows16; r++)
    for (int c = 0; c < cols16; c++) active[(size_t)r * (size_t)cols16 + (size_t)c] = !(c < 3 && r >= 2 && r < 6);
  aom_active_map_t map = {active, rows16, cols16};

  for (int f = 0; f < frames; f++) {
    if (!fgets(line, sizeof line, in)) break;  // "FRAME"
    for (int plane = 0; plane < 3; plane++) {
      const int pw = plane ? (w + 1) / 2 : w, ph = plane ? (h + 1) / 2 : h;
      for (int y = 0; y < ph; y++)
        if (fread(img.planes[plane] + y * img.stride[plane], 1, pw, in) != (size_t)pw) return 5;
    }
    if (f > 0 && aom_codec_control(&ctx, AOME_SET_ACTIVEMAP, &map)) return 6;
    if (aom_codec_encode(&ctx, &img, f, 1, 0)) return 7;
    aom_codec_iter_t it = NULL;
    const aom_codec_cx_pkt_t *pkt;
    while ((pkt = aom_codec_get_cx_data(&ctx, &it)))
      if (pkt->kind == AOM_CODEC_CX_FRAME_PKT) {
        put32(out, (unsigned)pkt->data.frame.sz);
        put32(out, (unsigned)pkt->data.frame.pts);
        put32(out, 0);
        fwrite(pkt->data.frame.buf, 1, pkt->data.frame.sz, out);
      }
  }
  aom_codec_destroy(&ctx);
  fclose(out);
  free(active);
  return 0;
}
