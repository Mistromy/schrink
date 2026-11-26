// jpegli behind a plain C function. Like libjpeg, jpegli reports errors with longjmp,
// which is caught here and turned into a return value.
#include <setjmp.h>

#include <cstdio>
#include <cstdlib>
#include <cstring>

#include "lib/jpegli/common.h"
#include "lib/jpegli/encode.h"

extern "C" {

struct shim_jpegli_options {
  int quality;            // 1-100, converted to jpegli's distance
  int xyb;                // XYB colour space
  int adaptive;           // adaptive quantisation
  int progressive_level;  // 0 sequential, 1-2 progressive
  int standard_tables;    // Annex K tables instead of jpegli's
  int subsampling;        // 0 default, 1 4:4:4, 2 4:2:2, 3 4:2:0
  int force_baseline;     // 8-bit quantisation tables
};

}  // extern "C"

namespace {

struct ShimError {
  jpeg_error_mgr base;
  jmp_buf jump;
  char* message;
  int message_len;
};

void OnError(j_common_ptr cinfo) {
  ShimError* err = reinterpret_cast<ShimError*>(cinfo->err);
  char text[JMSG_LENGTH_MAX];
  (*cinfo->err->format_message)(cinfo, text);
  if (err->message && err->message_len > 0) {
    std::strncpy(err->message, text, static_cast<size_t>(err->message_len) - 1);
    err->message[err->message_len - 1] = 0;
  }
  longjmp(err->jump, 1);
}

void NoOutput(j_common_ptr) {}

}  // namespace

// `pixels`: 8-bit RGB, rows packed. On success returns 0 and *out must be released
// with free(), through shim_jpeg_free.
extern "C" int shim_jpegli_encode(const unsigned char* pixels, int width, int height,
                                  const shim_jpegli_options* o, const unsigned char* icc,
                                  unsigned int icc_len, unsigned char** out,
                                  unsigned long* out_len, char* message, int message_len) {
  jpeg_compress_struct cinfo;
  ShimError err;
  unsigned char* volatile buffer = nullptr;
  unsigned long buffer_len = 0;

  std::memset(&cinfo, 0, sizeof(cinfo));
  cinfo.err = jpegli_std_error(&err.base);
  err.base.error_exit = OnError;
  err.base.output_message = NoOutput;
  err.message = message;
  err.message_len = message_len;
  *out = nullptr;
  *out_len = 0;

  if (setjmp(err.jump)) {
    jpegli_destroy_compress(&cinfo);
    std::free(buffer);
    return 1;
  }

  jpegli_create_compress(&cinfo);
  jpegli_mem_dest(&cinfo, const_cast<unsigned char**>(&buffer), &buffer_len);
  cinfo.image_width = static_cast<JDIMENSION>(width);
  cinfo.image_height = static_cast<JDIMENSION>(height);
  cinfo.input_components = 3;
  cinfo.in_color_space = JCS_RGB;
  jpegli_set_defaults(&cinfo);
  if (o->xyb) jpegli_set_xyb_mode(&cinfo);
  if (o->standard_tables) jpegli_use_standard_quant_tables(&cinfo);
  jpegli_enable_adaptive_quantization(&cinfo, o->adaptive ? TRUE : FALSE);
  jpegli_set_distance(&cinfo, jpegli_quality_to_distance(o->quality),
                      o->force_baseline ? TRUE : FALSE);
  if (!o->xyb && o->subsampling > 0) {
    int h = o->subsampling == 1 ? 1 : 2;
    int v = o->subsampling == 3 ? 2 : 1;
    cinfo.comp_info[0].h_samp_factor = h;
    cinfo.comp_info[0].v_samp_factor = v;
    for (int c = 1; c < 3; ++c) {
      cinfo.comp_info[c].h_samp_factor = 1;
      cinfo.comp_info[c].v_samp_factor = 1;
    }
  }
  jpegli_set_progressive_level(&cinfo, o->progressive_level);

  jpegli_start_compress(&cinfo, TRUE);
  // In XYB mode jpegli writes its own profile, which viewers need to show the colours.
  if (!o->xyb && icc && icc_len > 0) jpegli_write_icc_profile(&cinfo, icc, icc_len);
  while (cinfo.next_scanline < cinfo.image_height) {
    JSAMPROW row = const_cast<JSAMPROW>(
        &pixels[static_cast<size_t>(cinfo.next_scanline) * static_cast<size_t>(width) * 3]);
    jpegli_write_scanlines(&cinfo, &row, 1);
  }
  jpegli_finish_compress(&cinfo);
  jpegli_destroy_compress(&cinfo);

  *out = buffer;
  *out_len = buffer_len;
  return 0;
}
