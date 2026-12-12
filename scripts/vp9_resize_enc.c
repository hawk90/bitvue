// Encode raw I420 frames to VP9 IVF, changing the coded size mid-stream with
// vpx_codec_enc_config_set (VP9 codes the new size on an inter frame and
// predicts from scaled references).
// usage: vp9_resize_enc W0 H0 in0.yuv N0 W1 H1 in1.yuv N1 out.ivf tile_cols_log2
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <vpx/vpx_encoder.h>
#include <vpx/vp8cx.h>

static void put_le16(unsigned char *p, int v) { p[0] = v; p[1] = v >> 8; }
static void put_le32(unsigned char *p, unsigned v) { p[0] = v; p[1] = v >> 8; p[2] = v >> 16; p[3] = v >> 24; }

static void write_pkts(vpx_codec_ctx_t *c, FILE *out, int *count) {
  vpx_codec_iter_t it = NULL;
  const vpx_codec_cx_pkt_t *pkt;
  while ((pkt = vpx_codec_get_cx_data(c, &it))) {
    if (pkt->kind != VPX_CODEC_CX_FRAME_PKT) continue;
    unsigned char h[12];
    put_le32(h, (unsigned)pkt->data.frame.sz);
    put_le32(h + 4, (unsigned)pkt->data.frame.pts);
    put_le32(h + 8, 0);
    fwrite(h, 1, 12, out);
    fwrite(pkt->data.frame.buf, 1, pkt->data.frame.sz, out);
    (*count)++;
  }
}

int main(int argc, char **argv) {
  if (argc != 11) { fprintf(stderr, "bad args\n"); return 1; }
  int w[2] = {atoi(argv[1]), atoi(argv[5])}, hh[2] = {atoi(argv[2]), atoi(argv[6])};
  const char *in[2] = {argv[3], argv[7]};
  int n[2] = {atoi(argv[4]), atoi(argv[8])};
  int tiles = atoi(argv[10]);
  vpx_codec_iface_t *iface = vpx_codec_vp9_cx();
  vpx_codec_enc_cfg_t cfg;
  vpx_codec_enc_config_default(iface, &cfg, 0);
  cfg.g_w = w[0]; cfg.g_h = hh[0];
  cfg.g_timebase.num = 1; cfg.g_timebase.den = 30;
  cfg.rc_target_bitrate = 200;
  cfg.g_lag_in_frames = 0;  // no hidden ALTREF: every packet is one shown frame
  cfg.g_threads = 1;
  cfg.kf_max_dist = 1000;
  vpx_codec_ctx_t c;
  if (vpx_codec_enc_init(&c, iface, &cfg, 0)) { fprintf(stderr, "init\n"); return 1; }
  vpx_codec_control(&c, VP9E_SET_TILE_COLUMNS, tiles);
  vpx_codec_control(&c, VP8E_SET_CPUUSED, 8);
  FILE *out = fopen(argv[9], "wb");
  unsigned char ivf[32] = {0};
  memcpy(ivf, "DKIF", 4); put_le16(ivf + 6, 32); memcpy(ivf + 8, "VP90", 4);
  put_le16(ivf + 12, w[0]); put_le16(ivf + 14, hh[0]);
  put_le32(ivf + 16, 30); put_le32(ivf + 20, 1);
  fwrite(ivf, 1, 32, out);
  int count = 0, pts = 0;
  for (int s = 0; s < 2; s++) {
    if (s == 1) {
      cfg.g_w = w[1]; cfg.g_h = hh[1];
      if (vpx_codec_enc_config_set(&c, &cfg)) { fprintf(stderr, "cfg set: %s\n", vpx_codec_error_detail(&c)); return 1; }
    }
    FILE *f = fopen(in[s], "rb");
    vpx_image_t img;
    vpx_img_alloc(&img, VPX_IMG_FMT_I420, w[s], hh[s], 1);
    size_t fs = (size_t)w[s] * hh[s] * 3 / 2;
    unsigned char *buf = malloc(fs);
    for (int i = 0; i < n[s]; i++) {
      if (fread(buf, 1, fs, f) != fs) { fprintf(stderr, "short read\n"); return 1; }
      unsigned char *p = buf;
      for (int pl = 0; pl < 3; pl++) {
        int pw = pl ? (w[s] + 1) / 2 : w[s], ph = pl ? (hh[s] + 1) / 2 : hh[s];
        for (int y = 0; y < ph; y++) { memcpy(img.planes[pl] + y * img.stride[pl], p, pw); p += pw; }
      }
      if (vpx_codec_encode(&c, &img, pts++, 1, 0, VPX_DL_GOOD_QUALITY)) { fprintf(stderr, "enc\n"); return 1; }
      write_pkts(&c, out, &count);
    }
    free(buf); fclose(f); vpx_img_free(&img);
  }
  vpx_codec_encode(&c, NULL, -1, 1, 0, VPX_DL_GOOD_QUALITY);
  write_pkts(&c, out, &count);
  fseek(out, 24, SEEK_SET);
  unsigned char cnt[4]; put_le32(cnt, count); fwrite(cnt, 1, 4, out);
  fclose(out);
  vpx_codec_destroy(&c);
  fprintf(stderr, "%d packets\n", count);
  return 0;
}
