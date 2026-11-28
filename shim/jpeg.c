/* MozJPEG encoding behind a plain C function.
 * libjpeg reports errors with longjmp, which must never cross Rust code,
 * so it is caught here and turned into a return value. */
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "jpeglib.h"

typedef struct {
    int quality;          /* 0-100 */
    int fastest;          /* libjpeg-turbo defaults, no MozJPEG extensions */
    int progressive;
    int optimize_coding;
    int arithmetic;
    int smoothing;        /* 0-100 */
    int color_space;      /* 1 grey, 2 RGB, 3 YCbCr */
    int quant_table;      /* 0-8, -1 default */
    int trellis;
    int trellis_dc;
    int trellis_multipass;
    int trellis_opt_zero;
    int trellis_opt_table;
    int trellis_loops;
    int deringing;
    int subsampling;      /* 0 default, 1 4:4:4, 2 4:2:2, 3 4:2:0 */
    int chroma_quality;   /* 0-100, -1 same as quality */
    int force_baseline;   /* 8-bit quantisation tables, readable by every decoder */
    int restart_rows;     /* restart marker every n rows of blocks, 0 none */
    int optimize_scans;   /* -1 default, 0/1 */
    int dc_scan_mode;     /* -1 default, 0-2 */
    float lambda1;        /* trellis lambda log scales, < 0 default */
    float lambda2;
    int freq_split;       /* -1 default */
    int lambda_weights;   /* -1 default, 0/1 */
} shim_jpeg_options;

struct shim_error {
    struct jpeg_error_mgr base;
    jmp_buf jump;
    char *message;
    int message_len;
};

static void shim_error_exit(j_common_ptr cinfo) {
    struct shim_error *err = (struct shim_error *)cinfo->err;
    char text[JMSG_LENGTH_MAX];
    (*cinfo->err->format_message)(cinfo, text);
    if (err->message && err->message_len > 0) {
        strncpy(err->message, text, (size_t)err->message_len - 1);
        err->message[err->message_len - 1] = 0;
    }
    longjmp(err->jump, 1);
}

static void shim_no_output(j_common_ptr cinfo) { (void)cinfo; }

/* `pixels`: 8-bit RGB, 3 bytes per pixel, rows packed.
 * On success returns 0 and *out must be released with shim_jpeg_free. */
int shim_jpeg_encode(const unsigned char *pixels, int width, int height,
                     const shim_jpeg_options *o, const unsigned char *icc,
                     unsigned int icc_len, unsigned char **out,
                     unsigned long *out_len, char *message, int message_len) {
    struct jpeg_compress_struct cinfo;
    struct shim_error err;
    /* volatile: must survive the longjmp */
    unsigned char *volatile buffer = NULL;
    unsigned long buffer_len = 0;

    memset(&cinfo, 0, sizeof(cinfo));
    cinfo.err = jpeg_std_error(&err.base);
    err.base.error_exit = shim_error_exit;
    err.base.output_message = shim_no_output;
    err.message = message;
    err.message_len = message_len;
    *out = NULL;
    *out_len = 0;

    if (setjmp(err.jump)) {
        jpeg_destroy_compress(&cinfo);
        if (buffer) free(buffer);
        return 1;
    }

    jpeg_create_compress(&cinfo);
    jpeg_mem_dest(&cinfo, (unsigned char **)&buffer, &buffer_len);
    cinfo.image_width = (JDIMENSION)width;
    cinfo.image_height = (JDIMENSION)height;
    cinfo.input_components = 3;
    cinfo.in_color_space = JCS_RGB;

    jpeg_c_set_int_param(&cinfo, JINT_COMPRESS_PROFILE,
                         o->fastest ? JCP_FASTEST : JCP_MAX_COMPRESSION);
    jpeg_set_defaults(&cinfo);
    jpeg_set_colorspace(&cinfo, (J_COLOR_SPACE)o->color_space);

    if (!o->fastest) {
        if (o->quant_table >= 0)
            jpeg_c_set_int_param(&cinfo, JINT_BASE_QUANT_TBL_IDX, o->quant_table);
        jpeg_c_set_bool_param(&cinfo, JBOOLEAN_TRELLIS_QUANT, o->trellis);
        jpeg_c_set_bool_param(&cinfo, JBOOLEAN_TRELLIS_QUANT_DC, o->trellis_dc);
        jpeg_c_set_bool_param(&cinfo, JBOOLEAN_USE_SCANS_IN_TRELLIS, o->trellis_multipass);
        jpeg_c_set_bool_param(&cinfo, JBOOLEAN_TRELLIS_EOB_OPT, o->trellis_opt_zero);
        jpeg_c_set_bool_param(&cinfo, JBOOLEAN_TRELLIS_Q_OPT, o->trellis_opt_table);
        jpeg_c_set_int_param(&cinfo, JINT_TRELLIS_NUM_LOOPS, o->trellis_loops);
        jpeg_c_set_bool_param(&cinfo, JBOOLEAN_OVERSHOOT_DERINGING, o->deringing);
        if (o->optimize_scans >= 0)
            jpeg_c_set_bool_param(&cinfo, JBOOLEAN_OPTIMIZE_SCANS, o->optimize_scans);
        if (o->dc_scan_mode >= 0)
            jpeg_c_set_int_param(&cinfo, JINT_DC_SCAN_OPT_MODE, o->dc_scan_mode);
        if (o->lambda1 >= 0)
            jpeg_c_set_float_param(&cinfo, JFLOAT_LAMBDA_LOG_SCALE1, o->lambda1);
        if (o->lambda2 >= 0)
            jpeg_c_set_float_param(&cinfo, JFLOAT_LAMBDA_LOG_SCALE2, o->lambda2);
        if (o->freq_split >= 0)
            jpeg_c_set_int_param(&cinfo, JINT_TRELLIS_FREQ_SPLIT, o->freq_split);
        if (o->lambda_weights >= 0)
            jpeg_c_set_bool_param(&cinfo, JBOOLEAN_USE_LAMBDA_WEIGHT_TBL, o->lambda_weights);
    }
    cinfo.restart_in_rows = o->restart_rows;
    if (o->chroma_quality >= 0 && o->color_space == JCS_YCbCr) {
        /* Build the tables at the chroma quality, keep the chroma table, then redo luma. */
        JQUANT_TBL saved;
        jpeg_set_quality(&cinfo, o->chroma_quality, o->force_baseline);
        saved = *cinfo.quant_tbl_ptrs[1];
        jpeg_set_quality(&cinfo, o->quality, o->force_baseline);
        *cinfo.quant_tbl_ptrs[1] = saved;
    } else {
        jpeg_set_quality(&cinfo, o->quality, o->force_baseline);
    }
    cinfo.optimize_coding = o->optimize_coding ? TRUE : FALSE;
    cinfo.smoothing_factor = o->smoothing;
    if (o->arithmetic) {
        cinfo.arith_code = TRUE;
        cinfo.optimize_coding = FALSE;
    }

    if (o->color_space == JCS_YCbCr && o->subsampling > 0) {
        int h = o->subsampling == 1 ? 1 : 2;
        int v = o->subsampling == 3 ? 2 : 1;
        cinfo.comp_info[0].h_samp_factor = h;
        cinfo.comp_info[0].v_samp_factor = v;
        cinfo.comp_info[1].h_samp_factor = 1;
        cinfo.comp_info[1].v_samp_factor = 1;
        cinfo.comp_info[2].h_samp_factor = 1;
        cinfo.comp_info[2].v_samp_factor = 1;
    }

    if (o->progressive) {
        jpeg_simple_progression(&cinfo);
    } else {
        cinfo.num_scans = 0;
        cinfo.scan_info = NULL;
    }

    jpeg_start_compress(&cinfo, TRUE);
    if (icc && icc_len > 0) jpeg_write_icc_profile(&cinfo, icc, icc_len);

    while (cinfo.next_scanline < cinfo.image_height) {
        JSAMPROW row = (JSAMPROW)&pixels[(size_t)cinfo.next_scanline * (size_t)width * 3];
        jpeg_write_scanlines(&cinfo, &row, 1);
    }
    jpeg_finish_compress(&cinfo);
    jpeg_destroy_compress(&cinfo);

    *out = buffer;
    *out_len = buffer_len;
    return 0;
}

/* Lossless repack, like jpegtran: the compressed data is read and written again without
 * decoding to pixels, so every pixel stays exactly the same. Huffman tables are optimised,
 * and the scans made progressive (MozJPEG's scan search) when asked. Metadata segments
 * are not copied here; the Rust side puts the chosen ones back. */
int shim_jpeg_repack(const unsigned char *in, unsigned long in_len, int progressive,
                     int arithmetic, unsigned char **out, unsigned long *out_len,
                     char *message, int message_len) {
    struct jpeg_decompress_struct src;
    struct jpeg_compress_struct dst;
    struct shim_error err;
    unsigned char *volatile buffer = NULL;
    unsigned long buffer_len = 0;
    jvirt_barray_ptr *coefficients;

    memset(&src, 0, sizeof(src));
    memset(&dst, 0, sizeof(dst));
    src.err = jpeg_std_error(&err.base);
    dst.err = &err.base;
    err.base.error_exit = shim_error_exit;
    err.base.output_message = shim_no_output;
    err.message = message;
    err.message_len = message_len;
    *out = NULL;
    *out_len = 0;

    if (setjmp(err.jump)) {
        jpeg_destroy_compress(&dst);
        jpeg_destroy_decompress(&src);
        if (buffer) free(buffer);
        return 1;
    }

    jpeg_create_decompress(&src);
    jpeg_create_compress(&dst);
    jpeg_mem_src(&src, in, in_len);
    jpeg_read_header(&src, TRUE);
    coefficients = jpeg_read_coefficients(&src);

    /* MozJPEG's full profile searches for the smallest progressive scans; the fastest
     * profile keeps plain sequential (baseline-style) scans. */
    jpeg_c_set_int_param(&dst, JINT_COMPRESS_PROFILE,
                         progressive ? JCP_MAX_COMPRESSION : JCP_FASTEST);
    jpeg_copy_critical_parameters(&src, &dst);
    dst.optimize_coding = TRUE;
    dst.arith_code = arithmetic ? TRUE : FALSE;
    if (progressive) jpeg_simple_progression(&dst);

    jpeg_mem_dest(&dst, (unsigned char **)&buffer, &buffer_len);
    jpeg_write_coefficients(&dst, coefficients);
    jpeg_finish_compress(&dst);
    jpeg_finish_decompress(&src);
    jpeg_destroy_compress(&dst);
    jpeg_destroy_decompress(&src);

    *out = buffer;
    *out_len = buffer_len;
    return 0;
}

void shim_jpeg_free(unsigned char *buffer) { free(buffer); }
