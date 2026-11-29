/* libavif behind two plain C functions, so Rust never needs its struct layouts. */
#include <stdlib.h>
#include <string.h>

#include "avif/avif.h"

typedef struct {
    int quality;        /* 0-100, 100 with 4:4:4 is lossless */
    int quality_alpha;  /* 0-100, -1 same as quality */
    int lossless;
    int speed;          /* 0 slowest - 10 fastest */
    int subsampling;    /* 0 4:4:4, 1 4:2:2, 2 4:2:0, 3 4:0:0 */
    int depth;          /* 8, 10, 12 */
    int encoder;        /* 0 auto, 1 SVT-AV1, 2 libaom */
    int auto_tiling;
    int tile_rows_log2;
    int tile_cols_log2;
    int sharp_yuv;
    int threads;
    /* Encoder options as "key=value" lines, passed to SVT-AV1 or libaom as they are. */
    const char *extra;
    /* Metadata to store: EXIF (TIFF block) and XMP, each may be empty. */
    const unsigned char *exif;
    size_t exif_len;
    const unsigned char *xmp;
    size_t xmp_len;
    /* 1: limited ("TV") range YUV instead of full range. */
    int limited_range;
} shim_avif_options;

static void set_message(char *message, int len, const char *text) {
    if (message && len > 0) {
        strncpy(message, text, (size_t)len - 1);
        message[len - 1] = 0;
    }
}

/* `pixels`: RGB or RGBA, 8 bits, or 16 bits native-endian per channel.
 * On success returns 0 and *out must be released with shim_avif_free. */
int shim_avif_encode(const unsigned char *pixels, int width, int height, int channels,
                     int bits, const unsigned char *icc, unsigned int icc_len,
                     const shim_avif_options *o, unsigned char **out, size_t *out_len,
                     char *message, int message_len) {
    static const avifPixelFormat formats[] = {AVIF_PIXEL_FORMAT_YUV444, AVIF_PIXEL_FORMAT_YUV422,
                                              AVIF_PIXEL_FORMAT_YUV420, AVIF_PIXEL_FORMAT_YUV400};
    avifResult r;
    avifRWData output = AVIF_DATA_EMPTY;
    avifRGBImage rgb;
    avifImage *image;
    avifEncoder *encoder;
    avifPixelFormat format = o->lossless ? AVIF_PIXEL_FORMAT_YUV444 : formats[o->subsampling & 3];

    *out = NULL;
    *out_len = 0;
    image = avifImageCreate((uint32_t)width, (uint32_t)height, (uint32_t)o->depth, format);
    if (!image) {
        set_message(message, message_len, "out of memory");
        return 1;
    }
    if (o->lossless) {
        /* Without a colour transform, RGB survives exactly. */
        image->matrixCoefficients = AVIF_MATRIX_COEFFICIENTS_IDENTITY;
    }
    image->yuvRange = o->limited_range && !o->lossless ? AVIF_RANGE_LIMITED : AVIF_RANGE_FULL;
    if (icc && icc_len > 0) {
        r = avifImageSetProfileICC(image, icc, icc_len);
        if (r != AVIF_RESULT_OK) goto image_failed;
    }
    if (o->exif && o->exif_len > 0) {
        r = avifImageSetMetadataExif(image, o->exif, o->exif_len);
        if (r != AVIF_RESULT_OK) goto image_failed;
    }
    if (o->xmp && o->xmp_len > 0) {
        r = avifImageSetMetadataXMP(image, o->xmp, o->xmp_len);
        if (r != AVIF_RESULT_OK) goto image_failed;
    }

    avifRGBImageSetDefaults(&rgb, image);
    rgb.format = channels == 4 ? AVIF_RGB_FORMAT_RGBA : AVIF_RGB_FORMAT_RGB;
    rgb.depth = (uint32_t)bits;
    rgb.pixels = (uint8_t *)pixels;
    rgb.rowBytes = (uint32_t)(width * channels * (bits / 8));
    if (o->sharp_yuv) rgb.chromaDownsampling = AVIF_CHROMA_DOWNSAMPLING_SHARP_YUV;
    r = avifImageRGBToYUV(image, &rgb);
    if (r != AVIF_RESULT_OK) goto image_failed;

    encoder = avifEncoderCreate();
    if (!encoder) {
        avifImageDestroy(image);
        set_message(message, message_len, "out of memory");
        return 1;
    }
    encoder->maxThreads = o->threads;
    encoder->speed = o->speed;
    encoder->quality = o->lossless ? AVIF_QUALITY_LOSSLESS : o->quality;
    encoder->qualityAlpha = o->lossless ? AVIF_QUALITY_LOSSLESS
                            : o->quality_alpha < 0 ? o->quality
                                                   : o->quality_alpha;
    encoder->autoTiling = o->auto_tiling ? AVIF_TRUE : AVIF_FALSE;
    encoder->tileRowsLog2 = o->tile_rows_log2;
    encoder->tileColsLog2 = o->tile_cols_log2;
    encoder->codecChoice = o->encoder == 1   ? AVIF_CODEC_CHOICE_SVT
                           : o->encoder == 2 ? AVIF_CODEC_CHOICE_AOM
                                             : AVIF_CODEC_CHOICE_AUTO;
    if (o->extra) {
        /* One option per line. Bad names or values are reported by avifEncoderWrite. */
        const char *line = o->extra;
        while (*line) {
            char key[128], value[256];
            const char *end = strchr(line, '\n');
            const char *eq = strchr(line, '=');
            size_t len = end ? (size_t)(end - line) : strlen(line);
            if (eq && (size_t)(eq - line) < len) {
                size_t klen = (size_t)(eq - line), vlen = len - klen - 1;
                if (klen < sizeof(key) && vlen < sizeof(value)) {
                    memcpy(key, line, klen);
                    key[klen] = 0;
                    memcpy(value, eq + 1, vlen);
                    value[vlen] = 0;
                    r = avifEncoderSetCodecSpecificOption(encoder, key, value);
                    if (r != AVIF_RESULT_OK) {
                        set_message(message, message_len, avifResultToString(r));
                        avifEncoderDestroy(encoder);
                        avifImageDestroy(image);
                        return 1;
                    }
                }
            }
            if (!end) break;
            line = end + 1;
        }
    }

    r = avifEncoderWrite(encoder, image, &output);
    if (r != AVIF_RESULT_OK) {
        const char *detail = encoder->diag.error[0] ? encoder->diag.error : avifResultToString(r);
        set_message(message, message_len, detail);
        avifEncoderDestroy(encoder);
        avifImageDestroy(image);
        avifRWDataFree(&output);
        return 1;
    }
    avifEncoderDestroy(encoder);
    avifImageDestroy(image);

    *out = (unsigned char *)malloc(output.size);
    if (!*out) {
        avifRWDataFree(&output);
        set_message(message, message_len, "out of memory");
        return 1;
    }
    memcpy(*out, output.data, output.size);
    *out_len = output.size;
    avifRWDataFree(&output);
    return 0;

image_failed:
    set_message(message, message_len, avifResultToString(r));
    avifImageDestroy(image);
    return 1;
}

/* Decodes to RGBA, 8 or 16 bits native-endian. *pixels must be released with
 * shim_avif_free; *icc too, when set. */
static void copy_out(const avifRWData *from, unsigned char **to, size_t *to_len) {
    *to = NULL;
    *to_len = 0;
    if (from->size > 0) {
        *to = (unsigned char *)malloc(from->size);
        if (*to) {
            memcpy(*to, from->data, from->size);
            *to_len = from->size;
        }
    }
}

int shim_avif_decode(const unsigned char *data, size_t len, int threads, unsigned char **pixels,
                     int *width, int *height, int *bits, unsigned char **icc,
                     size_t *icc_len, unsigned char **exif, size_t *exif_len,
                     unsigned char **xmp, size_t *xmp_len, char *message, int message_len) {
    avifDecoder *decoder = avifDecoderCreate();
    avifImage *image = avifImageCreateEmpty();
    avifRGBImage rgb;
    avifResult r;
    size_t size;

    *pixels = NULL;
    *icc = NULL;
    *icc_len = 0;
    *exif = NULL;
    *exif_len = 0;
    *xmp = NULL;
    *xmp_len = 0;
    if (!decoder || !image) {
        if (decoder) avifDecoderDestroy(decoder);
        if (image) avifImageDestroy(image);
        set_message(message, message_len, "out of memory");
        return 1;
    }
    decoder->maxThreads = threads;
    r = avifDecoderReadMemory(decoder, image, data, len);
    if (r == AVIF_RESULT_OK) {
        avifRGBImageSetDefaults(&rgb, image);
        rgb.format = AVIF_RGB_FORMAT_RGBA;
        rgb.depth = image->depth > 8 ? 16 : 8;
        rgb.maxThreads = threads;
        size = (size_t)image->width * image->height * 4 * (rgb.depth / 8);
        *pixels = (unsigned char *)malloc(size);
        if (!*pixels) {
            r = AVIF_RESULT_OUT_OF_MEMORY;
        } else {
            rgb.pixels = *pixels;
            rgb.rowBytes = image->width * 4 * (rgb.depth / 8);
            r = avifImageYUVToRGB(image, &rgb);
        }
    }
    if (r != AVIF_RESULT_OK) {
        set_message(message, message_len, decoder->diag.error[0] ? decoder->diag.error
                                                                  : avifResultToString(r));
        free(*pixels);
        *pixels = NULL;
        avifImageDestroy(image);
        avifDecoderDestroy(decoder);
        return 1;
    }
    *width = (int)image->width;
    *height = (int)image->height;
    *bits = (int)rgb.depth;
    copy_out(&image->icc, icc, icc_len);
    copy_out(&image->exif, exif, exif_len);
    copy_out(&image->xmp, xmp, xmp_len);
    avifImageDestroy(image);
    avifDecoderDestroy(decoder);
    return 0;
}

void shim_avif_free(void *buffer) { free(buffer); }
