#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/avutil.h>
#include <libavutil/channel_layout.h>
#include <libavutil/dict.h>
#include <libavutil/error.h>
#include <libavutil/hwcontext.h>
#include <libavutil/imgutils.h>
#include <libavutil/pixfmt.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>

#define KINO_MAX_SUBS 32

typedef struct {
    int subtitle_index;
    int is_default;
    char codec_name[64];
    char language[32];
    char title[128];
} KinoProbeSub;

typedef struct {
    int has_duration;
    double duration_secs;
    char format_name[128];

    int has_video;
    int video_width;
    int video_height;
    double video_fps;
    char video_codec[64];

    int has_audio;
    int audio_sample_rate;
    int audio_channels;
    char audio_codec[64];

    int subtitle_count;
    KinoProbeSub subtitles[KINO_MAX_SUBS];
} KinoProbeResult;

static void init_av_once(void) {
    static int inited = 0;
    if (!inited) {
        av_log_set_level(AV_LOG_QUIET);
        inited = 1;
    }
}

static void copy_str(char *dst, size_t dst_len, const char *src) {
    if (!dst || dst_len == 0) return;
    if (!src) {
        dst[0] = '\0';
        return;
    }
    size_t n = strlen(src);
    if (n >= dst_len) n = dst_len - 1;
    memcpy(dst, src, n);
    dst[n] = '\0';
}

static void write_av_err(char *err_buf, int err_len, const char *prefix, int errnum) {
    if (!err_buf || err_len <= 0) return;
    char avbuf[128];
    av_strerror(errnum, avbuf, sizeof(avbuf));
    snprintf(err_buf, (size_t)err_len, "%s: %s", prefix, avbuf);
}

static int is_bitmap_subtitle_codec_id(enum AVCodecID id) {
    return id == AV_CODEC_ID_HDMV_PGS_SUBTITLE ||
           id == AV_CODEC_ID_DVD_SUBTITLE ||
           id == AV_CODEC_ID_DVB_SUBTITLE ||
           id == AV_CODEC_ID_XSUB ||
           id == AV_CODEC_ID_DVB_TELETEXT;
}

static double pick_fps(AVRational r) {
    if (r.num > 0 && r.den > 0) {
        double v = (double)r.num / (double)r.den;
        if (v >= 1.0 && v <= 240.0) return v;
    }
    return 0.0;
}

int kino_probe_file(const char *path, KinoProbeResult *out, char *err_buf, int err_len) {
    init_av_once();
    if (!path || !out) return -1;
    memset(out, 0, sizeof(*out));

    AVFormatContext *fmt = NULL;
    int ret = avformat_open_input(&fmt, path, NULL, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open media", ret);
        return ret;
    }

    fmt->probesize = 2 * 1024 * 1024;
    fmt->max_analyze_duration = 2 * AV_TIME_BASE;
    ret = avformat_find_stream_info(fmt, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to read stream info", ret);
        avformat_close_input(&fmt);
        return ret;
    }

    if (fmt->duration != AV_NOPTS_VALUE && fmt->duration > 0) {
        out->has_duration = 1;
        out->duration_secs = (double)fmt->duration / (double)AV_TIME_BASE;
    }
    if (fmt->iformat && fmt->iformat->name) {
        copy_str(out->format_name, sizeof(out->format_name), fmt->iformat->name);
    } else {
        copy_str(out->format_name, sizeof(out->format_name), "unknown");
    }

    int sub_stream_counter = 0;
    for (unsigned i = 0; i < fmt->nb_streams; i++) {
        AVStream *st = fmt->streams[i];
        AVCodecParameters *par = st->codecpar;
        if (!par) continue;

        if (par->codec_type == AVMEDIA_TYPE_VIDEO && !out->has_video) {
            if (st->disposition & AV_DISPOSITION_ATTACHED_PIC) continue;
            if (par->width <= 0 || par->height <= 0) continue;

            double fps = pick_fps(st->avg_frame_rate);
            if (fps <= 0.0) fps = pick_fps(st->r_frame_rate);
            if (fps <= 0.0) fps = 30.0;

            out->has_video = 1;
            out->video_width = par->width;
            out->video_height = par->height;
            out->video_fps = fps;
            copy_str(out->video_codec, sizeof(out->video_codec), avcodec_get_name(par->codec_id));
        } else if (par->codec_type == AVMEDIA_TYPE_AUDIO && !out->has_audio) {
            out->has_audio = 1;
            out->audio_sample_rate = par->sample_rate > 0 ? par->sample_rate : 48000;
            out->audio_channels = par->ch_layout.nb_channels > 0 ? par->ch_layout.nb_channels : 2;
            copy_str(out->audio_codec, sizeof(out->audio_codec), avcodec_get_name(par->codec_id));
        } else if (par->codec_type == AVMEDIA_TYPE_SUBTITLE) {
            int idx = sub_stream_counter++;
            if (!is_bitmap_subtitle_codec_id(par->codec_id) && out->subtitle_count < KINO_MAX_SUBS) {
                KinoProbeSub *sub = &out->subtitles[out->subtitle_count++];
                sub->subtitle_index = idx;
                sub->is_default = (st->disposition & AV_DISPOSITION_DEFAULT) ? 1 : 0;
                copy_str(sub->codec_name, sizeof(sub->codec_name), avcodec_get_name(par->codec_id));
                AVDictionaryEntry *lang = av_dict_get(st->metadata, "language", NULL, 0);
                if (lang && lang->value) copy_str(sub->language, sizeof(sub->language), lang->value);
                AVDictionaryEntry *title = av_dict_get(st->metadata, "title", NULL, 0);
                if (title && title->value) copy_str(sub->title, sizeof(sub->title), title->value);
            }
        }
    }

    avformat_close_input(&fmt);
    if (!out->has_video && !out->has_audio) {
        copy_str(err_buf, (size_t)err_len, "No playable audio or video track found in this file.");
        return -1;
    }
    return 0;
}

/* ==================== VIDEO DECODER (D3D11VA + NV12) ==================== */

typedef struct {
    AVFormatContext *fmt;
    AVCodecContext *codec;
    AVBufferRef *hw_device_ctx;
    struct SwsContext *sws;
    AVPacket *pkt;
    AVFrame *frame;
    AVFrame *sw_frame;
    int stream_idx;
    int out_w;
    int out_h;
    int hw_active;
    int eof_sent;
    double time_base;
    double start_secs;
    double last_pts;
    double fallback_frame_dur;
} KinoVideoCtx;

#ifdef _WIN32
static enum AVPixelFormat get_d3d11_format(AVCodecContext *ctx, const enum AVPixelFormat *pix_fmts) {
    (void)ctx;
    for (const enum AVPixelFormat *p = pix_fmts; *p != AV_PIX_FMT_NONE; p++) {
        if (*p == AV_PIX_FMT_D3D11) {
            return *p;
        }
    }
    /* Fallback automatico al primo formato software offerto dal decoder */
    return pix_fmts[0];
}
#endif

static int open_video_codec(KinoVideoCtx *v, const AVCodec *dec, AVCodecParameters *par, int try_hw) {
    AVCodecContext *c = avcodec_alloc_context3(dec);
    if (!c) return AVERROR(ENOMEM);

    int ret = avcodec_parameters_to_context(c, par);
    if (ret < 0) {
        avcodec_free_context(&c);
        return ret;
    }

    c->thread_count = try_hw ? 1 : 2;
    v->hw_active = 0;

#ifdef _WIN32
    if (try_hw) {
        AVBufferRef *hw = NULL;
        if (av_hwdevice_ctx_create(&hw, AV_HWDEVICE_TYPE_D3D11VA, NULL, NULL, 0) == 0 && hw) {
            c->hw_device_ctx = av_buffer_ref(hw);
            c->get_format = get_d3d11_format;
            c->extra_hw_frames = 1;
            v->hw_device_ctx = hw;
            v->hw_active = 1;
        }
    }
#endif

    ret = avcodec_open2(c, dec, NULL);
    if (ret < 0) {
        avcodec_free_context(&c);
        av_buffer_unref(&v->hw_device_ctx);
        v->hw_active = 0;
        return ret;
    }

    v->codec = c;
    return 0;
}

KinoVideoCtx *kino_video_open(
    const char *path,
    double start_secs,
    int out_w,
    int out_h,
    int use_hw,
    char *err_buf,
    int err_len
) {
    init_av_once();
    KinoVideoCtx *v = (KinoVideoCtx *)calloc(1, sizeof(KinoVideoCtx));
    if (!v) return NULL;
    v->stream_idx = -1;
    v->out_w = out_w;
    v->out_h = out_h;
    v->start_secs = start_secs > 0.001 ? start_secs : 0.0;
    v->last_pts = v->start_secs;

    int ret = avformat_open_input(&v->fmt, path, NULL, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open video", ret);
        free(v);
        return NULL;
    }

    v->fmt->probesize = 2 * 1024 * 1024;
    v->fmt->max_analyze_duration = 2 * AV_TIME_BASE;
    ret = avformat_find_stream_info(v->fmt, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to inspect video", ret);
        avformat_close_input(&v->fmt);
        free(v);
        return NULL;
    }

    for (unsigned i = 0; i < v->fmt->nb_streams; i++) {
        AVStream *st = v->fmt->streams[i];
        if (st->codecpar && st->codecpar->codec_type == AVMEDIA_TYPE_VIDEO &&
            !(st->disposition & AV_DISPOSITION_ATTACHED_PIC) &&
            st->codecpar->width > 0 && st->codecpar->height > 0) {
            v->stream_idx = (int)i;
            break;
        }
    }
    if (v->stream_idx < 0) {
        copy_str(err_buf, (size_t)err_len, "No video stream found");
        avformat_close_input(&v->fmt);
        free(v);
        return NULL;
    }

    for (unsigned i = 0; i < v->fmt->nb_streams; i++) {
        if ((int)i != v->stream_idx) {
            v->fmt->streams[i]->discard = AVDISCARD_ALL;
        }
    }

    AVStream *st = v->fmt->streams[v->stream_idx];
    const AVCodec *dec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!dec) {
        copy_str(err_buf, (size_t)err_len, "Unsupported video codec");
        avformat_close_input(&v->fmt);
        free(v);
        return NULL;
    }

    ret = open_video_codec(v, dec, st->codecpar, use_hw);
    if (ret < 0 && use_hw) {
        /* Fallback automatico software se D3D11VA fallisce all'apertura */
        ret = open_video_codec(v, dec, st->codecpar, 0);
    }
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open video decoder", ret);
        avformat_close_input(&v->fmt);
        free(v);
        return NULL;
    }

    v->time_base = av_q2d(st->time_base);
    double fps = pick_fps(st->avg_frame_rate);
    if (fps <= 0.0) fps = pick_fps(st->r_frame_rate);
    if (fps <= 0.0) fps = 30.0;
    v->fallback_frame_dur = 1.0 / fps;

    v->pkt = av_packet_alloc();
    v->frame = av_frame_alloc();
    v->sw_frame = v->hw_active ? av_frame_alloc() : NULL;
    if (!v->pkt || !v->frame || (v->hw_active && !v->sw_frame)) {
        copy_str(err_buf, (size_t)err_len, "Out of memory allocating video buffers");
        /* cleanup via kino_video_close */
        if (v->pkt) av_packet_free(&v->pkt);
        if (v->frame) av_frame_free(&v->frame);
        if (v->sw_frame) av_frame_free(&v->sw_frame);
        avcodec_free_context(&v->codec);
        av_buffer_unref(&v->hw_device_ctx);
        avformat_close_input(&v->fmt);
        free(v);
        return NULL;
    }

    if (v->start_secs > 0.001) {
        int64_t ts = (int64_t)(v->start_secs / v->time_base);
        av_seek_frame(v->fmt, v->stream_idx, ts, AVSEEK_FLAG_BACKWARD);
        avcodec_flush_buffers(v->codec);
    }

    return v;
}

static int copy_or_convert_to_nv12(KinoVideoCtx *v, AVFrame *src, uint8_t *dst_nv12, int dst_len) {
    int y_size = v->out_w * v->out_h;
    int uv_h = v->out_h / 2;
    int uv_size = v->out_w * uv_h;
    if (dst_len < y_size + uv_size) return -1;

    uint8_t *dst_y = dst_nv12;
    uint8_t *dst_uv = dst_nv12 + y_size;

    /* Fast path: già NV12 alla stessa risoluzione -> copia diretta per riga, zero swscale */
    if (src->format == AV_PIX_FMT_NV12 && src->width == v->out_w && src->height == v->out_h) {
        for (int row = 0; row < v->out_h; row++) {
            memcpy(dst_y + row * v->out_w, src->data[0] + row * src->linesize[0], (size_t)v->out_w);
        }
        for (int row = 0; row < uv_h; row++) {
            memcpy(dst_uv + row * v->out_w, src->data[1] + row * src->linesize[1], (size_t)v->out_w);
        }
        return 0;
    }

    v->sws = sws_getCachedContext(
        v->sws,
        src->width,
        src->height,
        (enum AVPixelFormat)src->format,
        v->out_w,
        v->out_h,
        AV_PIX_FMT_NV12,
        SWS_BILINEAR,
        NULL,
        NULL,
        NULL
    );
    if (!v->sws) return -1;

    uint8_t *dst_planes[4] = { dst_y, dst_uv, NULL, NULL };
    int dst_linesizes[4] = { v->out_w, v->out_w, 0, 0 };
    int h = sws_scale(
        v->sws,
        (const uint8_t *const *)src->data,
        src->linesize,
        0,
        src->height,
        dst_planes,
        dst_linesizes
    );
    return h > 0 ? 0 : -1;
}

int kino_video_read_nv12(
    KinoVideoCtx *v,
    uint8_t *dst_nv12,
    int dst_len,
    double min_pts,
    double *out_pts
) {
    if (!v || !dst_nv12) return -1;

    for (;;) {
        int ret = avcodec_receive_frame(v->codec, v->frame);
        if (ret == 0) {
            int64_t ts = v->frame->best_effort_timestamp;
            double pts = (ts != AV_NOPTS_VALUE)
                ? (double)ts * v->time_base
                : (v->last_pts + v->fallback_frame_dur);
            v->last_pts = pts;

            /* Salta frame precedenti al seek target o decimation (es. 2x/4x) */
            double threshold = v->start_secs > min_pts ? v->start_secs : min_pts;
            if (threshold > 0.001 && pts + v->fallback_frame_dur * 0.5 < threshold) {
                av_frame_unref(v->frame);
                continue;
            }

            AVFrame *src = v->frame;
#ifdef _WIN32
            if (v->frame->format == AV_PIX_FMT_D3D11) {
                av_frame_unref(v->sw_frame);
                if (av_hwframe_transfer_data(v->sw_frame, v->frame, 0) < 0) {
                    av_frame_unref(v->frame);
                    return -1;
                }
                src = v->sw_frame;
            }
#endif

            int conv = copy_or_convert_to_nv12(v, src, dst_nv12, dst_len);
            av_frame_unref(v->frame);
            if (src == v->sw_frame) av_frame_unref(v->sw_frame);
            if (conv < 0) return -1;

            if (out_pts) *out_pts = pts;
            return 1;
        } else if (ret == AVERROR_EOF) {
            return 0;
        } else if (ret != AVERROR(EAGAIN)) {
            return ret;
        }

        if (v->eof_sent) return 0;

        for (;;) {
            int r = av_read_frame(v->fmt, v->pkt);
            if (r < 0) {
                avcodec_send_packet(v->codec, NULL);
                v->eof_sent = 1;
                break;
            }
            if (v->pkt->stream_index != v->stream_idx) {
                av_packet_unref(v->pkt);
                continue;
            }
            int s = avcodec_send_packet(v->codec, v->pkt);
            av_packet_unref(v->pkt);
            if (s < 0 && s != AVERROR(EAGAIN)) {
                /* Salta pacchetti corrotti invece di abortire */
                continue;
            }
            break;
        }
    }
}

void kino_video_close(KinoVideoCtx *v) {
    if (!v) return;
    if (v->sws) sws_freeContext(v->sws);
    if (v->pkt) av_packet_free(&v->pkt);
    if (v->frame) av_frame_free(&v->frame);
    if (v->sw_frame) av_frame_free(&v->sw_frame);
    if (v->codec) avcodec_free_context(&v->codec);
    if (v->hw_device_ctx) av_buffer_unref(&v->hw_device_ctx);
    if (v->fmt) avformat_close_input(&v->fmt);
    free(v);
}

/* ==================== AUDIO DECODER (libavcodec + libswresample) ==================== */

typedef struct {
    AVFormatContext *fmt;
    AVCodecContext *codec;
    SwrContext *swr;
    AVPacket *pkt;
    AVFrame *frame;
    int stream_idx;
    int out_sample_rate;
    int out_channels;
    int eof_sent;
    int flushed_swr;
    double time_base;
    double start_secs;
    float *stash;
    int stash_cap;
    int stash_len;
    int stash_pos;
} KinoAudioCtx;

KinoAudioCtx *kino_audio_open(
    const char *path,
    double start_secs,
    int out_sample_rate,
    int out_channels,
    char *err_buf,
    int err_len
) {
    init_av_once();
    KinoAudioCtx *a = (KinoAudioCtx *)calloc(1, sizeof(KinoAudioCtx));
    if (!a) return NULL;
    a->stream_idx = -1;
    a->out_sample_rate = out_sample_rate > 0 ? out_sample_rate : 48000;
    a->out_channels = out_channels > 0 ? out_channels : 2;
    a->start_secs = start_secs > 0.001 ? start_secs : 0.0;

    int ret = avformat_open_input(&a->fmt, path, NULL, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open audio", ret);
        free(a);
        return NULL;
    }

    a->fmt->probesize = 2 * 1024 * 1024;
    a->fmt->max_analyze_duration = 2 * AV_TIME_BASE;
    ret = avformat_find_stream_info(a->fmt, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to inspect audio", ret);
        avformat_close_input(&a->fmt);
        free(a);
        return NULL;
    }

    for (unsigned i = 0; i < a->fmt->nb_streams; i++) {
        AVStream *st = a->fmt->streams[i];
        if (st->codecpar && st->codecpar->codec_type == AVMEDIA_TYPE_AUDIO) {
            a->stream_idx = (int)i;
            break;
        }
    }
    if (a->stream_idx < 0) {
        copy_str(err_buf, (size_t)err_len, "No audio stream found");
        avformat_close_input(&a->fmt);
        free(a);
        return NULL;
    }

    for (unsigned i = 0; i < a->fmt->nb_streams; i++) {
        if ((int)i != a->stream_idx) {
            a->fmt->streams[i]->discard = AVDISCARD_ALL;
        }
    }

    AVStream *st = a->fmt->streams[a->stream_idx];
    const AVCodec *dec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!dec) {
        copy_str(err_buf, (size_t)err_len, "Unsupported audio codec");
        avformat_close_input(&a->fmt);
        free(a);
        return NULL;
    }

    a->codec = avcodec_alloc_context3(dec);
    if (!a->codec || avcodec_parameters_to_context(a->codec, st->codecpar) < 0) {
        copy_str(err_buf, (size_t)err_len, "Failed to configure audio decoder");
        if (a->codec) avcodec_free_context(&a->codec);
        avformat_close_input(&a->fmt);
        free(a);
        return NULL;
    }
    a->codec->thread_count = 1;

    ret = avcodec_open2(a->codec, dec, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open audio decoder", ret);
        avcodec_free_context(&a->codec);
        avformat_close_input(&a->fmt);
        free(a);
        return NULL;
    }

    AVChannelLayout out_layout;
    av_channel_layout_default(&out_layout, a->out_channels);
    AVChannelLayout in_layout;
    if (a->codec->ch_layout.nb_channels > 0) {
        av_channel_layout_copy(&in_layout, &a->codec->ch_layout);
    } else {
        av_channel_layout_default(&in_layout, 2);
    }

    ret = swr_alloc_set_opts2(
        &a->swr,
        &out_layout,
        AV_SAMPLE_FMT_FLT,
        a->out_sample_rate,
        &in_layout,
        a->codec->sample_fmt,
        a->codec->sample_rate > 0 ? a->codec->sample_rate : 48000,
        0,
        NULL
    );
    av_channel_layout_uninit(&out_layout);
    av_channel_layout_uninit(&in_layout);

    if (ret < 0 || !a->swr || swr_init(a->swr) < 0) {
        copy_str(err_buf, (size_t)err_len, "Failed to initialize audio resampler");
        if (a->swr) swr_free(&a->swr);
        avcodec_free_context(&a->codec);
        avformat_close_input(&a->fmt);
        free(a);
        return NULL;
    }

    a->time_base = av_q2d(st->time_base);
    a->pkt = av_packet_alloc();
    a->frame = av_frame_alloc();
    if (!a->pkt || !a->frame) {
        copy_str(err_buf, (size_t)err_len, "Out of memory allocating audio buffers");
        if (a->pkt) av_packet_free(&a->pkt);
        if (a->frame) av_frame_free(&a->frame);
        swr_free(&a->swr);
        avcodec_free_context(&a->codec);
        avformat_close_input(&a->fmt);
        free(a);
        return NULL;
    }

    if (a->start_secs > 0.001) {
        int64_t ts = (int64_t)(a->start_secs / a->time_base);
        av_seek_frame(a->fmt, a->stream_idx, ts, AVSEEK_FLAG_BACKWARD);
        avcodec_flush_buffers(a->codec);
    }

    return a;
}

static int drain_stash(KinoAudioCtx *a, float *dst, int max_samples) {
    int avail = a->stash_len - a->stash_pos;
    if (avail <= 0) return 0;
    int take = avail < max_samples ? avail : max_samples;
    memcpy(dst, a->stash + a->stash_pos, (size_t)take * sizeof(float));
    a->stash_pos += take;
    if (a->stash_pos >= a->stash_len) {
        a->stash_pos = 0;
        a->stash_len = 0;
    }
    return take;
}

int kino_audio_read_f32(KinoAudioCtx *a, float *dst, int max_samples) {
    if (!a || !dst || max_samples <= 0) return -1;

    int from_stash = drain_stash(a, dst, max_samples);
    if (from_stash > 0) return from_stash;

    for (;;) {
        int ret = avcodec_receive_frame(a->codec, a->frame);
        if (ret == 0) {
            if (a->start_secs > 0.001 && a->frame->best_effort_timestamp != AV_NOPTS_VALUE) {
                double pts = (double)a->frame->best_effort_timestamp * a->time_base;
                double frame_dur = (double)a->frame->nb_samples /
                    (double)(a->codec->sample_rate > 0 ? a->codec->sample_rate : 48000);
                if (pts + frame_dur < a->start_secs) {
                    av_frame_unref(a->frame);
                    continue;
                }
            }

            int out_frames = swr_get_out_samples(a->swr, a->frame->nb_samples);
            if (out_frames < 1) {
                av_frame_unref(a->frame);
                continue;
            }
            int needed = out_frames * a->out_channels;
            if (needed > a->stash_cap) {
                float *new_buf = (float *)realloc(a->stash, (size_t)needed * sizeof(float));
                if (!new_buf) {
                    av_frame_unref(a->frame);
                    return -1;
                }
                a->stash = new_buf;
                a->stash_cap = needed;
            }

            uint8_t *out_planes[1] = { (uint8_t *)a->stash };
            int converted = swr_convert(
                a->swr,
                out_planes,
                out_frames,
                (const uint8_t **)a->frame->extended_data,
                a->frame->nb_samples
            );
            av_frame_unref(a->frame);
            if (converted <= 0) continue;

            a->stash_len = converted * a->out_channels;
            a->stash_pos = 0;
            return drain_stash(a, dst, max_samples);
        } else if (ret == AVERROR_EOF) {
            if (!a->flushed_swr) {
                a->flushed_swr = 1;
                int delayed = swr_get_out_samples(a->swr, 0);
                if (delayed > 0) {
                    int needed = delayed * a->out_channels;
                    if (needed > a->stash_cap) {
                        float *new_buf = (float *)realloc(a->stash, (size_t)needed * sizeof(float));
                        if (new_buf) {
                            a->stash = new_buf;
                            a->stash_cap = needed;
                        }
                    }
                    if (a->stash && needed <= a->stash_cap) {
                        uint8_t *out_planes[1] = { (uint8_t *)a->stash };
                        int converted = swr_convert(a->swr, out_planes, delayed, NULL, 0);
                        if (converted > 0) {
                            a->stash_len = converted * a->out_channels;
                            a->stash_pos = 0;
                            return drain_stash(a, dst, max_samples);
                        }
                    }
                }
            }
            return 0;
        } else if (ret != AVERROR(EAGAIN)) {
            return ret;
        }

        if (a->eof_sent) return 0;

        for (;;) {
            int r = av_read_frame(a->fmt, a->pkt);
            if (r < 0) {
                avcodec_send_packet(a->codec, NULL);
                a->eof_sent = 1;
                break;
            }
            if (a->pkt->stream_index != a->stream_idx) {
                av_packet_unref(a->pkt);
                continue;
            }
            int s = avcodec_send_packet(a->codec, a->pkt);
            av_packet_unref(a->pkt);
            if (s < 0 && s != AVERROR(EAGAIN)) {
                continue;
            }
            break;
        }
    }
}

void kino_audio_close(KinoAudioCtx *a) {
    if (!a) return;
    free(a->stash);
    if (a->pkt) av_packet_free(&a->pkt);
    if (a->frame) av_frame_free(&a->frame);
    if (a->swr) swr_free(&a->swr);
    if (a->codec) avcodec_free_context(&a->codec);
    if (a->fmt) avformat_close_input(&a->fmt);
    free(a);
}

/* ==================== SUBTITLE EXTRACTION (in-process) ==================== */

typedef void (*KinoSubCallback)(double start_secs, double end_secs, const char *text, void *user_data);

/* Estrae il campo testo da una riga ASS generata da avcodec_decode_subtitle2:
 * formato "ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text" (8 virgole). */
static const char *extract_ass_rect_text(const char *ass) {
    if (!ass) return NULL;
    int commas = 0;
    const char *p = ass;
    while (*p && commas < 8) {
        if (*p == ',') commas++;
        p++;
    }
    return (commas == 8) ? p : ass;
}

int kino_extract_subtitles(
    const char *path,
    int subtitle_index,
    KinoSubCallback cb,
    void *user_data,
    char *err_buf,
    int err_len
) {
    init_av_once();
    if (!path || !cb || subtitle_index < 0) return -1;

    AVFormatContext *fmt = NULL;
    int ret = avformat_open_input(&fmt, path, NULL, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open media for subtitles", ret);
        return ret;
    }

    fmt->probesize = 2 * 1024 * 1024;
    fmt->max_analyze_duration = 2 * AV_TIME_BASE;
    ret = avformat_find_stream_info(fmt, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to inspect subtitles", ret);
        avformat_close_input(&fmt);
        return ret;
    }

    int stream_idx = -1;
    int sub_counter = 0;
    for (unsigned i = 0; i < fmt->nb_streams; i++) {
        AVStream *st = fmt->streams[i];
        if (st->codecpar && st->codecpar->codec_type == AVMEDIA_TYPE_SUBTITLE) {
            if (sub_counter == subtitle_index) {
                stream_idx = (int)i;
                break;
            }
            sub_counter++;
        }
    }

    if (stream_idx < 0) {
        copy_str(err_buf, (size_t)err_len, "Subtitle track not found");
        avformat_close_input(&fmt);
        return -1;
    }

    for (unsigned i = 0; i < fmt->nb_streams; i++) {
        if ((int)i != stream_idx) {
            fmt->streams[i]->discard = AVDISCARD_ALL;
        }
    }

    AVStream *st = fmt->streams[stream_idx];
    const AVCodec *dec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!dec) {
        copy_str(err_buf, (size_t)err_len, "Unsupported subtitle codec");
        avformat_close_input(&fmt);
        return -1;
    }

    AVCodecContext *codec = avcodec_alloc_context3(dec);
    if (!codec || avcodec_parameters_to_context(codec, st->codecpar) < 0 ||
        avcodec_open2(codec, dec, NULL) < 0) {
        copy_str(err_buf, (size_t)err_len, "Failed to open subtitle decoder");
        if (codec) avcodec_free_context(&codec);
        avformat_close_input(&fmt);
        return -1;
    }

    AVPacket *pkt = av_packet_alloc();
    if (!pkt) {
        copy_str(err_buf, (size_t)err_len, "Out of memory allocating subtitle packet");
        avcodec_free_context(&codec);
        avformat_close_input(&fmt);
        return -1;
    }

    double time_base = av_q2d(st->time_base);
    while (av_read_frame(fmt, pkt) >= 0) {
        if (pkt->stream_index != stream_idx) {
            av_packet_unref(pkt);
            continue;
        }
        AVSubtitle sub;
        memset(&sub, 0, sizeof(sub));
        int got_sub = 0;
        int dec_ret = avcodec_decode_subtitle2(codec, &sub, &got_sub, pkt);
        if (dec_ret >= 0 && got_sub) {
            double base_pts = (pkt->pts != AV_NOPTS_VALUE)
                ? (double)pkt->pts * time_base
                : ((pkt->dts != AV_NOPTS_VALUE) ? (double)pkt->dts * time_base : 0.0);
            double start = base_pts + (double)sub.start_display_time / 1000.0;
            double end;
            if (sub.end_display_time > sub.start_display_time && sub.end_display_time < 36000000u) {
                end = base_pts + (double)sub.end_display_time / 1000.0;
            } else if (pkt->duration > 0) {
                end = base_pts + (double)pkt->duration * time_base;
            } else {
                end = start + 3.0;
            }
            if (start < 0.0) start = 0.0;
            if (end < start) end = start;

            for (unsigned r = 0; r < sub.num_rects; r++) {
                AVSubtitleRect *rect = sub.rects[r];
                if (!rect) continue;
                const char *txt = NULL;
                if (rect->type == SUBTITLE_ASS && rect->ass) {
                    txt = extract_ass_rect_text(rect->ass);
                } else if (rect->type == SUBTITLE_TEXT && rect->text) {
                    txt = rect->text;
                }
                if (txt && txt[0] != '\0') {
                    cb(start, end, txt, user_data);
                }
            }
            avsubtitle_free(&sub);
        }
        av_packet_unref(pkt);
    }

    av_packet_free(&pkt);
    avcodec_free_context(&codec);
    avformat_close_input(&fmt);
    return 0;
}
