#ifdef _WIN32
#define COBJMACROS
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <d3d11.h>
#include <d3d11_1.h>
#include <dxgi1_2.h>
#else
#include <pthread.h>
#endif

#ifdef __APPLE__
#include <CoreVideo/CoreVideo.h>
#include <IOSurface/IOSurface.h>
#endif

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
#ifdef _WIN32
#include <libavutil/hwcontext_d3d11va.h>
#elif !defined(__APPLE__)
#include <libavutil/hwcontext_drm.h>
#endif
#include <libavutil/imgutils.h>
#include <libavutil/pixdesc.h>
#include <libavutil/pixfmt.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>

#define KINO_MAX_SUBS 32
#define KINO_GPU_SLOTS 4
#define KINO_NEED_CPU_BUF (-2)
#define KINO_PKT_QUEUE_MAX_LEN 2048
#define KINO_PKT_QUEUE_MAX_BYTES (64 * 1024 * 1024)

#ifdef _WIN32
typedef SRWLOCK KinoMutex;
#define kino_mutex_init(m) InitializeSRWLock(m)
#define kino_mutex_lock(m) AcquireSRWLockExclusive(m)
#define kino_mutex_unlock(m) ReleaseSRWLockExclusive(m)
#define kino_mutex_destroy(m) ((void)(m))

static const GUID KINO_IID_ID3D10Multithread = {
    0x9B7E4E00, 0x342C, 0x4106, { 0xA1, 0x9F, 0x4F, 0x27, 0x04, 0xF6, 0x89, 0xF0 }
};
static const GUID KINO_IID_ID3D11Device1 = {
    0xa04bfb29, 0x08ef, 0x43d6, { 0xa4, 0x9c, 0xa9, 0xbd, 0xbd, 0xcb, 0xe6, 0x86 }
};
static const GUID KINO_IID_ID3D11Texture2D = {
    0x6f15aaf2, 0xd208, 0x4e89, { 0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c }
};
static const GUID KINO_IID_IDXGIResource1 = {
    0x30961379, 0x4609, 0x4a41, { 0x99, 0x8e, 0x54, 0xfe, 0x56, 0x7e, 0xe0, 0xc1 }
};
static const GUID KINO_IID_IDXGIKeyedMutex = {
    0x9d8e1289, 0xd7b3, 0x465f, { 0x81, 0x26, 0x25, 0x0e, 0x34, 0x9a, 0xf8, 0x5d }
};
static const GUID KINO_IID_IDXGIDevice = {
    0x54ec77fa, 0x1377, 0x44e6, { 0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c }
};
static const GUID KINO_IID_IDXGIFactory1 = {
    0x770aae78, 0xf26f, 0x4dba, { 0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87 }
};

typedef struct KinoID3D10Multithread KinoID3D10Multithread;
typedef struct {
    HRESULT (STDMETHODCALLTYPE *QueryInterface)(KinoID3D10Multithread *This, const GUID *riid, void **ppv);
    ULONG (STDMETHODCALLTYPE *AddRef)(KinoID3D10Multithread *This);
    ULONG (STDMETHODCALLTYPE *Release)(KinoID3D10Multithread *This);
    void (STDMETHODCALLTYPE *Enter)(KinoID3D10Multithread *This);
    void (STDMETHODCALLTYPE *Leave)(KinoID3D10Multithread *This);
    BOOL (STDMETHODCALLTYPE *SetMultithreadProtected)(KinoID3D10Multithread *This, BOOL bMTProtect);
    BOOL (STDMETHODCALLTYPE *GetMultithreadProtected)(KinoID3D10Multithread *This);
} KinoID3D10MultithreadVtbl;
struct KinoID3D10Multithread {
    KinoID3D10MultithreadVtbl *lpVtbl;
};
#else
typedef pthread_mutex_t KinoMutex;
#define kino_mutex_init(m) pthread_mutex_init((m), NULL)
#define kino_mutex_lock(m) pthread_mutex_lock(m)
#define kino_mutex_unlock(m) pthread_mutex_unlock(m)
#define kino_mutex_destroy(m) pthread_mutex_destroy(m)
#endif

typedef struct {
    int subtitle_index;
    int is_default;
    int is_bitmap;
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

    char meta_title[256];
    char meta_artist[256];
    char meta_album[256];
    char meta_album_artist[256];
    char meta_date[64];
    char meta_genre[128];
    char meta_track[32];
    int has_cover_art;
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
           id == AV_CODEC_ID_XSUB;
}

static double pick_fps(AVRational r) {
    if (r.num > 0 && r.den > 0) {
        double v = (double)r.num / (double)r.den;
        if (v >= 1.0 && v <= 240.0) return v;
    }
    return 0.0;
}

static int is_blank_str(const char *s) {
    if (!s) return 1;
    while (*s) {
        if (*s != ' ' && *s != '\t' && *s != '\r' && *s != '\n') return 0;
        s++;
    }
    return 1;
}

static const char *find_meta_tag(
    AVFormatContext *fmt,
    AVStream *audio_st,
    const char *const *keys,
    int nkeys
) {
    for (int i = 0; i < nkeys; i++) {
        if (fmt && fmt->metadata) {
            AVDictionaryEntry *e = av_dict_get(fmt->metadata, keys[i], NULL, 0);
            if (e && !is_blank_str(e->value)) return e->value;
        }
    }
    if (audio_st && audio_st->metadata) {
        for (int i = 0; i < nkeys; i++) {
            AVDictionaryEntry *e = av_dict_get(audio_st->metadata, keys[i], NULL, 0);
            if (e && !is_blank_str(e->value)) return e->value;
        }
    }
    return NULL;
}

static int fill_probe_result(AVFormatContext *fmt, KinoProbeResult *out, char *err_buf, int err_len) {
    memset(out, 0, sizeof(*out));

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
    AVStream *first_audio_st = NULL;
    for (unsigned i = 0; i < fmt->nb_streams; i++) {
        AVStream *st = fmt->streams[i];
        AVCodecParameters *par = st->codecpar;
        if (!par) continue;

        if (par->codec_type == AVMEDIA_TYPE_VIDEO) {
            if (st->disposition & AV_DISPOSITION_ATTACHED_PIC) {
                if (st->attached_pic.size > 0) out->has_cover_art = 1;
                continue;
            }
            if (out->has_video) continue;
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
            first_audio_st = st;
            out->has_audio = 1;
            out->audio_sample_rate = par->sample_rate > 0 ? par->sample_rate : 48000;
#if LIBAVCODEC_VERSION_INT >= AV_VERSION_INT(59, 24, 100)
            out->audio_channels = par->ch_layout.nb_channels > 0 ? par->ch_layout.nb_channels : 2;
#else
            out->audio_channels = par->channels > 0 ? par->channels : 2;
#endif
            copy_str(out->audio_codec, sizeof(out->audio_codec), avcodec_get_name(par->codec_id));
        } else if (par->codec_type == AVMEDIA_TYPE_SUBTITLE) {
            int idx = sub_stream_counter++;
            if (out->subtitle_count < KINO_MAX_SUBS) {
                KinoProbeSub *sub = &out->subtitles[out->subtitle_count++];
                sub->subtitle_index = idx;
                sub->is_default = (st->disposition & AV_DISPOSITION_DEFAULT) ? 1 : 0;
                sub->is_bitmap = is_bitmap_subtitle_codec_id(par->codec_id) ? 1 : 0;
                copy_str(sub->codec_name, sizeof(sub->codec_name), avcodec_get_name(par->codec_id));
                AVDictionaryEntry *lang = av_dict_get(st->metadata, "language", NULL, 0);
                if (lang && lang->value) copy_str(sub->language, sizeof(sub->language), lang->value);
                AVDictionaryEntry *title = av_dict_get(st->metadata, "title", NULL, 0);
                if (title && title->value) copy_str(sub->title, sizeof(sub->title), title->value);
            }
        }
    }

    if (!out->has_video && !out->has_audio) {
        copy_str(err_buf, (size_t)err_len, "No playable audio or video track found in this file.");
        return -1;
    }

    static const char *const k_title[] = { "title" };
    static const char *const k_artist[] = { "artist" };
    static const char *const k_album[] = { "album" };
    static const char *const k_album_artist[] = { "album_artist", "albumartist", "TPE2" };
    static const char *const k_date[] = { "date", "year", "TYER", "TDRC" };
    static const char *const k_genre[] = { "genre" };
    static const char *const k_track[] = { "track", "tracknumber" };

    copy_str(out->meta_title, sizeof(out->meta_title), find_meta_tag(fmt, first_audio_st, k_title, 1));
    copy_str(out->meta_artist, sizeof(out->meta_artist), find_meta_tag(fmt, first_audio_st, k_artist, 1));
    copy_str(out->meta_album, sizeof(out->meta_album), find_meta_tag(fmt, first_audio_st, k_album, 1));
    copy_str(out->meta_album_artist, sizeof(out->meta_album_artist), find_meta_tag(fmt, first_audio_st, k_album_artist, 3));
    copy_str(out->meta_date, sizeof(out->meta_date), find_meta_tag(fmt, first_audio_st, k_date, 4));
    copy_str(out->meta_genre, sizeof(out->meta_genre), find_meta_tag(fmt, first_audio_st, k_genre, 1));
    copy_str(out->meta_track, sizeof(out->meta_track), find_meta_tag(fmt, first_audio_st, k_track, 2));
    return 0;
}

static int extract_cover_from_fmt(
    AVFormatContext *fmt,
    int max_side,
    uint8_t **out_rgba,
    int *out_w,
    int *out_h
) {
    if (!fmt || !out_rgba || !out_w || !out_h) return -1;
    *out_rgba = NULL;
    *out_w = 0;
    *out_h = 0;

    AVStream *pic_st = NULL;
    for (unsigned i = 0; i < fmt->nb_streams; i++) {
        AVStream *st = fmt->streams[i];
        if ((st->disposition & AV_DISPOSITION_ATTACHED_PIC) &&
            st->attached_pic.size > 0 &&
            st->codecpar) {
            pic_st = st;
            break;
        }
    }
    if (!pic_st) return 1;

    const AVCodec *dec = avcodec_find_decoder(pic_st->codecpar->codec_id);
    if (!dec) return -1;

    AVCodecContext *cc = avcodec_alloc_context3(dec);
    if (!cc) return -1;

    int ret = avcodec_parameters_to_context(cc, pic_st->codecpar);
    if (ret < 0 || avcodec_open2(cc, dec, NULL) < 0) {
        avcodec_free_context(&cc);
        return -1;
    }

    AVFrame *frame = av_frame_alloc();
    if (!frame) {
        avcodec_free_context(&cc);
        return -1;
    }

    ret = avcodec_send_packet(cc, &pic_st->attached_pic);
    if (ret < 0 && ret != AVERROR(EAGAIN)) {
        av_frame_free(&frame);
        avcodec_free_context(&cc);
        return -1;
    }

    ret = avcodec_receive_frame(cc, frame);
    if (ret == AVERROR(EAGAIN)) {
        avcodec_send_packet(cc, NULL);
        ret = avcodec_receive_frame(cc, frame);
    }
    if (ret < 0 || frame->width <= 0 || frame->height <= 0) {
        av_frame_free(&frame);
        avcodec_free_context(&cc);
        return -1;
    }

    int dst_w = frame->width;
    int dst_h = frame->height;
    if (max_side > 0 && (dst_w > max_side || dst_h > max_side)) {
        if (dst_w >= dst_h) {
            dst_h = (int)((double)dst_h * (double)max_side / (double)dst_w + 0.5);
            dst_w = max_side;
        } else {
            dst_w = (int)((double)dst_w * (double)max_side / (double)dst_h + 0.5);
            dst_h = max_side;
        }
        if (dst_w < 1) dst_w = 1;
        if (dst_h < 1) dst_h = 1;
    }
    if (dst_w <= 0 || dst_h <= 0 || dst_w > 4096 || dst_h > 4096) {
        av_frame_free(&frame);
        avcodec_free_context(&cc);
        return -1;
    }

    struct SwsContext *sws = sws_getContext(
        frame->width, frame->height, (enum AVPixelFormat)frame->format,
        dst_w, dst_h, AV_PIX_FMT_RGBA,
        SWS_BICUBIC, NULL, NULL, NULL
    );
    if (!sws) {
        av_frame_free(&frame);
        avcodec_free_context(&cc);
        return -1;
    }

    size_t byte_len = (size_t)dst_w * (size_t)dst_h * 4;
    uint8_t *buf = (uint8_t *)malloc(byte_len);
    if (!buf) {
        sws_freeContext(sws);
        av_frame_free(&frame);
        avcodec_free_context(&cc);
        return -1;
    }

    uint8_t *dst_planes[4] = { buf, NULL, NULL, NULL };
    int dst_linesizes[4] = { dst_w * 4, 0, 0, 0 };
    sws_scale(
        sws,
        (const uint8_t *const *)frame->data,
        frame->linesize,
        0,
        frame->height,
        dst_planes,
        dst_linesizes
    );

    sws_freeContext(sws);
    av_frame_free(&frame);
    avcodec_free_context(&cc);

    *out_rgba = buf;
    *out_w = dst_w;
    *out_h = dst_h;
    return 0;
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

    ret = fill_probe_result(fmt, out, err_buf, err_len);
    avformat_close_input(&fmt);
    return ret;
}

/* ==================== SHARED DEMUXER (single AVFormatContext) ==================== */

typedef struct {
    AVPacket **items;
    int cap;
    int head;
    int tail;
    int len;
    size_t bytes;
} PktQueue;

static void pkt_queue_clear(PktQueue *q) {
    if (!q || !q->items) return;
    while (q->len > 0) {
        AVPacket *p = q->items[q->head];
        q->head = (q->head + 1) % q->cap;
        q->len--;
        if (p) av_packet_free(&p);
    }
    q->head = 0;
    q->tail = 0;
    q->bytes = 0;
    if (q->cap > 32) {
        free(q->items);
        q->items = NULL;
        q->cap = 0;
    }
}

static void pkt_queue_free(PktQueue *q) {
    pkt_queue_clear(q);
    free(q->items);
    q->items = NULL;
    q->cap = 0;
}

static int pkt_queue_push(PktQueue *q, AVPacket *src_move) {
    size_t pkt_bytes = src_move->size > 0 ? (size_t)src_move->size : 0;
    if (q->len >= KINO_PKT_QUEUE_MAX_LEN ||
        (q->len > 0 && q->bytes + pkt_bytes > KINO_PKT_QUEUE_MAX_BYTES)) {
        return -1;
    }
    if (q->len == q->cap) {
        int new_cap = q->cap > 0 ? q->cap * 2 : 16;
        if (new_cap > KINO_PKT_QUEUE_MAX_LEN) new_cap = KINO_PKT_QUEUE_MAX_LEN;
        AVPacket **next = (AVPacket **)calloc((size_t)new_cap, sizeof(AVPacket *));
        if (!next) return -1;
        for (int i = 0; i < q->len; i++) {
            next[i] = q->items[(q->head + i) % q->cap];
        }
        free(q->items);
        q->items = next;
        q->cap = new_cap;
        q->head = 0;
        q->tail = q->len;
    }
    AVPacket *slot = av_packet_alloc();
    if (!slot) return -1;
    av_packet_move_ref(slot, src_move);
    q->items[q->tail] = slot;
    q->tail = (q->tail + 1) % q->cap;
    q->len++;
    q->bytes += pkt_bytes;
    return 0;
}

static int pkt_queue_pop(PktQueue *q, AVPacket *dst) {
    if (q->len <= 0) return 0;
    AVPacket *p = q->items[q->head];
    q->items[q->head] = NULL;
    q->head = (q->head + 1) % q->cap;
    q->len--;
    size_t pkt_bytes = (p && p->size > 0) ? (size_t)p->size : 0;
    q->bytes = q->bytes >= pkt_bytes ? (q->bytes - pkt_bytes) : 0;
    av_packet_move_ref(dst, p);
    av_packet_free(&p);
    return 1;
}

typedef struct {
    AVFormatContext *fmt;
    AVPacket *read_pkt;
    int video_stream_idx;
    int audio_stream_idx;
    int want_video;
    int want_audio;
    int eof;
    int refcount;
    PktQueue video_q;
    PktQueue audio_q;
    KinoMutex lock;
} KinoDemuxer;

KinoDemuxer *kino_demuxer_open(
    const char *path,
    double start_secs,
    int want_video,
    int want_audio,
    char *err_buf,
    int err_len
) {
    init_av_once();
    KinoDemuxer *d = (KinoDemuxer *)calloc(1, sizeof(KinoDemuxer));
    if (!d) return NULL;
    d->video_stream_idx = -1;
    d->audio_stream_idx = -1;
    d->want_video = want_video ? 1 : 0;
    d->want_audio = want_audio ? 1 : 0;
    d->refcount = 1;
    kino_mutex_init(&d->lock);

    int ret = avformat_open_input(&d->fmt, path, NULL, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open media", ret);
        kino_mutex_destroy(&d->lock);
        free(d);
        return NULL;
    }

    d->fmt->probesize = 2 * 1024 * 1024;
    d->fmt->max_analyze_duration = 2 * AV_TIME_BASE;
    ret = avformat_find_stream_info(d->fmt, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to inspect media", ret);
        avformat_close_input(&d->fmt);
        kino_mutex_destroy(&d->lock);
        free(d);
        return NULL;
    }

    for (unsigned i = 0; i < d->fmt->nb_streams; i++) {
        AVStream *st = d->fmt->streams[i];
        if (!st->codecpar) continue;
        if (d->want_video && d->video_stream_idx < 0 &&
            st->codecpar->codec_type == AVMEDIA_TYPE_VIDEO &&
            !(st->disposition & AV_DISPOSITION_ATTACHED_PIC) &&
            st->codecpar->width > 0 && st->codecpar->height > 0) {
            d->video_stream_idx = (int)i;
        } else if (d->want_audio && d->audio_stream_idx < 0 &&
                   st->codecpar->codec_type == AVMEDIA_TYPE_AUDIO) {
            d->audio_stream_idx = (int)i;
        }
    }

    for (unsigned i = 0; i < d->fmt->nb_streams; i++) {
        int idx = (int)i;
        if (idx != d->video_stream_idx && idx != d->audio_stream_idx) {
            d->fmt->streams[i]->discard = AVDISCARD_ALL;
        }
    }

    d->read_pkt = av_packet_alloc();
    if (!d->read_pkt) {
        copy_str(err_buf, (size_t)err_len, "Out of memory allocating demuxer packet");
        avformat_close_input(&d->fmt);
        kino_mutex_destroy(&d->lock);
        free(d);
        return NULL;
    }

    if (start_secs > 0.001) {
        int seek_stream = (d->video_stream_idx >= 0) ? d->video_stream_idx : d->audio_stream_idx;
        if (seek_stream >= 0) {
            AVStream *st = d->fmt->streams[seek_stream];
            double tb = av_q2d(st->time_base);
            if (tb > 0.0) {
                int64_t ts = (int64_t)(start_secs / tb);
                av_seek_frame(d->fmt, seek_stream, ts, AVSEEK_FLAG_BACKWARD);
            }
        }
    }

    return d;
}

int kino_demuxer_probe(KinoDemuxer *d, KinoProbeResult *out, char *err_buf, int err_len) {
    if (!d || !d->fmt || !out) return -1;
    return fill_probe_result(d->fmt, out, err_buf, err_len);
}

int kino_demuxer_extract_cover(
    KinoDemuxer *d,
    int max_side,
    uint8_t **out_rgba,
    int *out_w,
    int *out_h
) {
    if (!d || !d->fmt) return -1;
    kino_mutex_lock(&d->lock);
    int rc = extract_cover_from_fmt(d->fmt, max_side, out_rgba, out_w, out_h);
    kino_mutex_unlock(&d->lock);
    return rc;
}

void kino_free_buffer(uint8_t *buf) {
    free(buf);
}

/* ==================== CHAPTERS + DISPLAY ASPECT ==================== */

int kino_demuxer_chapter_count(KinoDemuxer *d) {
    if (!d || !d->fmt) return 0;
    return (int)d->fmt->nb_chapters;
}

int kino_demuxer_chapter_info(
    KinoDemuxer *d,
    int idx,
    double *out_start,
    double *out_end,
    char *title,
    int title_len
) {
    if (!d || !d->fmt || idx < 0 || (unsigned)idx >= d->fmt->nb_chapters) return -1;
    const AVChapter *ch = d->fmt->chapters[idx];
    if (!ch) return -1;
    double tb = av_q2d(ch->time_base);
    if (out_start) *out_start = (ch->start != AV_NOPTS_VALUE) ? (double)ch->start * tb : 0.0;
    if (out_end) *out_end = (ch->end != AV_NOPTS_VALUE) ? (double)ch->end * tb : -1.0;
    if (title && title_len > 0) {
        AVDictionaryEntry *t = av_dict_get(ch->metadata, "title", NULL, 0);
        copy_str(title, (size_t)title_len, (t && !is_blank_str(t->value)) ? t->value : "");
    }
    return 0;
}

/* Rapporto d'aspetto di visualizzazione (DAR) del flusso video, 0 se sconosciuto. */
static double stream_display_aspect(AVFormatContext *fmt, AVStream *st) {
    if (!fmt || !st || !st->codecpar) return 0.0;
    int w = st->codecpar->width;
    int h = st->codecpar->height;
    if (w <= 0 || h <= 0) return 0.0;
    AVRational sar = av_guess_sample_aspect_ratio(fmt, st, NULL);
    double s = (sar.num > 0 && sar.den > 0) ? av_q2d(sar) : 1.0;
    if (s < 0.1 || s > 10.0) s = 1.0;
    return ((double)w * s) / (double)h;
}

double kino_demuxer_display_aspect(KinoDemuxer *d) {
    if (!d || !d->fmt || d->video_stream_idx < 0) return 0.0;
    return stream_display_aspect(d->fmt, d->fmt->streams[d->video_stream_idx]);
}

static void kino_demuxer_retain(KinoDemuxer *d) {
    if (!d) return;
    kino_mutex_lock(&d->lock);
    d->refcount++;
    kino_mutex_unlock(&d->lock);
}

static void kino_demuxer_detach(KinoDemuxer *d, int is_video) {
    if (!d) return;
    kino_mutex_lock(&d->lock);
    if (is_video) {
        d->want_video = 0;
        pkt_queue_clear(&d->video_q);
        if (d->video_stream_idx >= 0 && d->fmt) {
            d->fmt->streams[d->video_stream_idx]->discard = AVDISCARD_ALL;
        }
    } else {
        d->want_audio = 0;
        pkt_queue_clear(&d->audio_q);
        if (d->audio_stream_idx >= 0 && d->fmt) {
            d->fmt->streams[d->audio_stream_idx]->discard = AVDISCARD_ALL;
        }
    }
    kino_mutex_unlock(&d->lock);
}

void kino_demuxer_release(KinoDemuxer *d) {
    if (!d) return;
    kino_mutex_lock(&d->lock);
    d->refcount--;
    int dead = (d->refcount <= 0);
    kino_mutex_unlock(&d->lock);
    if (!dead) return;

    pkt_queue_free(&d->video_q);
    pkt_queue_free(&d->audio_q);
    if (d->read_pkt) av_packet_free(&d->read_pkt);
    if (d->fmt) avformat_close_input(&d->fmt);
    kino_mutex_destroy(&d->lock);
    free(d);
}

/* Ritorna 1 se ha letto un pacchetto per lo stream richiesto, 0 su EOF. */
static int kino_demuxer_read_packet(KinoDemuxer *d, int is_video, AVPacket *out_pkt) {
    kino_mutex_lock(&d->lock);
    PktQueue *my_q = is_video ? &d->video_q : &d->audio_q;
    PktQueue *other_q = is_video ? &d->audio_q : &d->video_q;
    int my_idx = is_video ? d->video_stream_idx : d->audio_stream_idx;
    int other_idx = is_video ? d->audio_stream_idx : d->video_stream_idx;

    if (pkt_queue_pop(my_q, out_pkt)) {
        kino_mutex_unlock(&d->lock);
        return 1;
    }

    while (!d->eof) {
        int r = av_read_frame(d->fmt, d->read_pkt);
        if (r < 0) {
            d->eof = 1;
            break;
        }
        if (d->read_pkt->stream_index == my_idx) {
            av_packet_move_ref(out_pkt, d->read_pkt);
            kino_mutex_unlock(&d->lock);
            return 1;
        }
        int other_wanted = is_video ? d->want_audio : d->want_video;
        if (other_wanted && d->read_pkt->stream_index == other_idx) {
            if (pkt_queue_push(other_q, d->read_pkt) < 0) {
                av_packet_unref(d->read_pkt);
            }
        } else {
            av_packet_unref(d->read_pkt);
        }
    }

    kino_mutex_unlock(&d->lock);
    return 0;
}

/* ==================== ZERO-COPY D3D11 GPU POOL (Windows) ==================== */

#ifdef _WIN32
/* Precompiled vs_4_0 fullscreen triangle shader (compiled with fxc /O3 /Qstrip_reflect /Qstrip_debug /Qstrip_priv). */
static const uint8_t KINO_D3D11_VS_BC[] = {
     68,  88,  66,  67,  96,  62, 222, 220,  25,  50,   8, 102,  56, 234,  16,  73,
     86, 158, 198, 183,   1,   0,   0,   0, 252,   1,   0,   0,   3,   0,   0,   0,
     44,   0,   0,   0,  96,   0,   0,   0, 184,   0,   0,   0,  73,  83,  71,  78,
     44,   0,   0,   0,   1,   0,   0,   0,   8,   0,   0,   0,  32,   0,   0,   0,
      0,   0,   0,   0,   6,   0,   0,   0,   1,   0,   0,   0,   0,   0,   0,   0,
      1,   1,   0,   0,  83,  86,  95,  86, 101, 114, 116, 101, 120,  73,  68,   0,
     79,  83,  71,  78,  80,   0,   0,   0,   2,   0,   0,   0,   8,   0,   0,   0,
     56,   0,   0,   0,   0,   0,   0,   0,   1,   0,   0,   0,   3,   0,   0,   0,
      0,   0,   0,   0,  15,   0,   0,   0,  68,   0,   0,   0,   0,   0,   0,   0,
      0,   0,   0,   0,   3,   0,   0,   0,   1,   0,   0,   0,   3,  12,   0,   0,
     83,  86,  95,  80, 111, 115, 105, 116, 105, 111, 110,   0,  84,  69,  88,  67,
     79,  79,  82,  68,   0, 171, 171, 171,  83,  72,  68,  82,  60,   1,   0,   0,
     64,   0,   1,   0,  79,   0,   0,   0,  96,   0,   0,   4,  18,  16,  16,   0,
      0,   0,   0,   0,   6,   0,   0,   0, 103,   0,   0,   4, 242,  32,  16,   0,
      0,   0,   0,   0,   1,   0,   0,   0, 101,   0,   0,   3,  50,  32,  16,   0,
      1,   0,   0,   0, 104,   0,   0,   2,   1,   0,   0,   0,  41,   0,   0,   7,
     18,   0,  16,   0,   0,   0,   0,   0,  10,  16,  16,   0,   0,   0,   0,   0,
      1,  64,   0,   0,   1,   0,   0,   0,   1,   0,   0,   7,  18,   0,  16,   0,
      0,   0,   0,   0,  10,   0,  16,   0,   0,   0,   0,   0,   1,  64,   0,   0,
      2,   0,   0,   0,  86,   0,   0,   5,  18,   0,  16,   0,   0,   0,   0,   0,
     10,   0,  16,   0,   0,   0,   0,   0,  50,   0,   0,   9,  18,  32,  16,   0,
      0,   0,   0,   0,  10,   0,  16,   0,   0,   0,   0,   0,   1,  64,   0,   0,
      0,   0,   0,  64,   1,  64,   0,   0,   0,   0, 128, 191,   1,   0,   0,   7,
     66,   0,  16,   0,   0,   0,   0,   0,  10,  16,  16,   0,   0,   0,   0,   0,
      1,  64,   0,   0,   2,   0,   0,   0,  86,   0,   0,   5,  34,   0,  16,   0,
      0,   0,   0,   0,  42,   0,  16,   0,   0,   0,   0,   0,  50,   0,   0,  10,
     34,  32,  16,   0,   0,   0,   0,   0,  26,   0,  16, 128,  65,   0,   0,   0,
      0,   0,   0,   0,   1,  64,   0,   0,   0,   0,   0,  64,   1,  64,   0,   0,
      0,   0, 128,  63,  54,   0,   0,   5,  50,  32,  16,   0,   1,   0,   0,   0,
     70,   0,  16,   0,   0,   0,   0,   0,  54,   0,   0,   8, 194,  32,  16,   0,
      0,   0,   0,   0,   2,  64,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,
      0,   0,   0,   0,   0,   0, 128,  63,  62,   0,   0,   1
};

/* Precompiled ps_4_0 NV12/P010 -> RGBA8 shader with sub-pixel crop clamp, scaling, range, and color matrix. */
static const uint8_t KINO_D3D11_PS_BC[] = {
     68,  88,  66,  67, 193,  51,  49, 168, 164,  63, 240,  77,  81,  79, 252, 165,
     69, 241,  47, 200,   1,   0,   0,   0, 220,   3,   0,   0,   3,   0,   0,   0,
     44,   0,   0,   0, 132,   0,   0,   0, 184,   0,   0,   0,  73,  83,  71,  78,
     80,   0,   0,   0,   2,   0,   0,   0,   8,   0,   0,   0,  56,   0,   0,   0,
      0,   0,   0,   0,   1,   0,   0,   0,   3,   0,   0,   0,   0,   0,   0,   0,
     15,   0,   0,   0,  68,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,
      3,   0,   0,   0,   1,   0,   0,   0,   3,   3,   0,   0,  83,  86,  95,  80,
    111, 115, 105, 116, 105, 111, 110,   0,  84,  69,  88,  67,  79,  79,  82,  68,
      0, 171, 171, 171,  79,  83,  71,  78,  44,   0,   0,   0,   1,   0,   0,   0,
      8,   0,   0,   0,  32,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,   0,
      3,   0,   0,   0,   0,   0,   0,   0,  15,   0,   0,   0,  83,  86,  95,  84,
     97, 114, 103, 101, 116,   0, 171, 171,  83,  72,  68,  82,  28,   3,   0,   0,
     64,   0,   0,   0, 199,   0,   0,   0,  89,   0,   0,   4,  70, 142,  32,   0,
      0,   0,   0,   0,   7,   0,   0,   0,  90,   0,   0,   3,   0,  96,  16,   0,
      0,   0,   0,   0,  88,  24,   0,   4,   0, 112,  16,   0,   0,   0,   0,   0,
     85,  85,   0,   0,  88,  24,   0,   4,   0, 112,  16,   0,   1,   0,   0,   0,
     85,  85,   0,   0,  98,  16,   0,   3,  50,  16,  16,   0,   1,   0,   0,   0,
    101,   0,   0,   3, 242,  32,  16,   0,   0,   0,   0,   0, 104,   0,   0,   2,
      2,   0,   0,   0,  56,   0,   0,   8,  50,   0,  16,   0,   0,   0,   0,   0,
     70,  16,  16,   0,   1,   0,   0,   0,  70, 128,  32,   0,   0,   0,   0,   0,
      2,   0,   0,   0,  52,   0,   0,   8, 194,   0,  16,   0,   0,   0,   0,   0,
      6,   4,  16,   0,   0,   0,   0,   0,   6, 132,  32,   0,   0,   0,   0,   0,
      0,   0,   0,   0,  52,   0,   0,   8,  50,   0,  16,   0,   0,   0,   0,   0,
     70,   0,  16,   0,   0,   0,   0,   0,  70, 128,  32,   0,   0,   0,   0,   0,
      1,   0,   0,   0,  51,   0,   0,   8,  50,   0,  16,   0,   0,   0,   0,   0,
     70,   0,  16,   0,   0,   0,   0,   0, 230, 138,  32,   0,   0,   0,   0,   0,
      1,   0,   0,   0,  69,   0,   0,   9, 242,   0,  16,   0,   1,   0,   0,   0,
     70,   0,  16,   0,   0,   0,   0,   0,  70, 126,  16,   0,   1,   0,   0,   0,
      0,  96,  16,   0,   0,   0,   0,   0,   0,   0,   0,   9,  50,   0,  16,   0,
      0,   0,   0,   0,  70,   0,  16,   0,   1,   0,   0,   0, 166, 138,  32, 128,
     65,   0,   0,   0,   0,   0,   0,   0,   3,   0,   0,   0,  56,   0,   0,   8,
     50,   0,  16,   0,   0,   0,   0,   0,  70,   0,  16,   0,   0,   0,   0,   0,
    246, 143,  32,   0,   0,   0,   0,   0,   3,   0,   0,   0,  51,   0,   0,   8,
    194,   0,  16,   0,   0,   0,   0,   0, 166,  14,  16,   0,   0,   0,   0,   0,
    166, 142,  32,   0,   0,   0,   0,   0,   0,   0,   0,   0,  69,   0,   0,   9,
    242,   0,  16,   0,   1,   0,   0,   0, 230,  10,  16,   0,   0,   0,   0,   0,
     70, 126,  16,   0,   0,   0,   0,   0,   0,  96,  16,   0,   0,   0,   0,   0,
      0,   0,   0,   9,  66,   0,  16,   0,   0,   0,   0,   0,  10,   0,  16,   0,
      1,   0,   0,   0,  10, 128,  32, 128,  65,   0,   0,   0,   0,   0,   0,   0,
      3,   0,   0,   0,  56,   0,   0,   8, 130,   0,  16,   0,   0,   0,   0,   0,
     10,   0,  16,   0,   0,   0,   0,   0,  26, 128,  32,   0,   0,   0,   0,   0,
      4,   0,   0,   0,  50,   0,   0,  10, 130,   0,  16,   0,   0,   0,   0,   0,
     42,   0,  16,   0,   0,   0,   0,   0,  26, 128,  32,   0,   0,   0,   0,   0,
      3,   0,   0,   0,  58,   0,  16,   0,   0,   0,   0,   0,  50,  32,   0,  10,
     18,  32,  16,   0,   0,   0,   0,   0,  42, 128,  32,   0,   0,   0,   0,   0,
      4,   0,   0,   0,  26,   0,  16,   0,   0,   0,   0,   0,  58,   0,  16,   0,
      0,   0,   0,   0,  56,   0,   0,   8, 130,   0,  16,   0,   0,   0,   0,   0,
     10,   0,  16,   0,   0,   0,   0,   0,  26, 128,  32,   0,   0,   0,   0,   0,
      5,   0,   0,   0,  50,   0,   0,  10, 130,   0,  16,   0,   0,   0,   0,   0,
     42,   0,  16,   0,   0,   0,   0,   0,  26, 128,  32,   0,   0,   0,   0,   0,
      3,   0,   0,   0,  58,   0,  16,   0,   0,   0,   0,   0,  50,  32,   0,  10,
     34,  32,  16,   0,   0,   0,   0,   0,  42, 128,  32,   0,   0,   0,   0,   0,
      5,   0,   0,   0,  26,   0,  16,   0,   0,   0,   0,   0,  58,   0,  16,   0,
      0,   0,   0,   0,  56,   0,   0,   8,  18,   0,  16,   0,   0,   0,   0,   0,
     10,   0,  16,   0,   0,   0,   0,   0,  26, 128,  32,   0,   0,   0,   0,   0,
      6,   0,   0,   0,  50,   0,   0,  10,  18,   0,  16,   0,   0,   0,   0,   0,
     42,   0,  16,   0,   0,   0,   0,   0,  26, 128,  32,   0,   0,   0,   0,   0,
      3,   0,   0,   0,  10,   0,  16,   0,   0,   0,   0,   0,  50,  32,   0,  10,
     66,  32,  16,   0,   0,   0,   0,   0,  42, 128,  32,   0,   0,   0,   0,   0,
      6,   0,   0,   0,  26,   0,  16,   0,   0,   0,   0,   0,  10,   0,  16,   0,
      0,   0,   0,   0,  54,   0,   0,   5, 130,  32,  16,   0,   0,   0,   0,   0,
      1,  64,   0,   0,   0,   0, 128,  63,  62,   0,   0,   1
};

typedef HRESULT (WINAPI *KinoFnD3D11CreateDevice)(
    IDXGIAdapter *pAdapter,
    D3D_DRIVER_TYPE DriverType,
    HMODULE Software,
    UINT Flags,
    const D3D_FEATURE_LEVEL *pFeatureLevels,
    UINT FeatureLevels,
    UINT SDKVersion,
    ID3D11Device **ppDevice,
    D3D_FEATURE_LEVEL *pFeatureLevel,
    ID3D11DeviceContext **ppImmediateContext
);
typedef HRESULT (WINAPI *KinoFnCreateDXGIFactory1)(const GUID *riid, void **ppFactory);

static volatile LONG g_kino_win_pool_seq = 0;

static int64_t kino_pack_luid(LUID luid) {
    return (int64_t)(((uint64_t)(uint32_t)luid.HighPart << 32) | (uint32_t)luid.LowPart);
}

static int64_t kino_query_device_luid(ID3D11Device *dev) {
    if (!dev) return 0;
    IDXGIDevice *dxgi_dev = NULL;
    if (FAILED(ID3D11Device_QueryInterface(dev, &KINO_IID_IDXGIDevice, (void **)&dxgi_dev)) || !dxgi_dev) {
        return 0;
    }
    IDXGIAdapter *adapter = NULL;
    int64_t packed = 0;
    if (SUCCEEDED(IDXGIDevice_GetAdapter(dxgi_dev, &adapter)) && adapter) {
        DXGI_ADAPTER_DESC desc;
        memset(&desc, 0, sizeof(desc));
        if (SUCCEEDED(IDXGIAdapter_GetDesc(adapter, &desc))) {
            packed = kino_pack_luid(desc.AdapterLuid);
        }
        IDXGIAdapter_Release(adapter);
    }
    IDXGIDevice_Release(dxgi_dev);
    return packed;
}

typedef struct {
    AVBufferRef *hw_device_ctx;
    ID3D11Device *device;
    ID3D11DeviceContext *ctx;
    uint64_t pool_id;
    int64_t adapter_luid;
    int out_w;
    int out_h;

    ID3D11Texture2D *slot_tex[KINO_GPU_SLOTS];
    IDXGIKeyedMutex *slot_km[KINO_GPU_SLOTS];
    HANDLE slot_handle[KINO_GPU_SLOTS];
    UINT slot_tex_w[KINO_GPU_SLOTS];
    UINT slot_tex_h[KINO_GPU_SLOTS];
    DXGI_FORMAT slot_fmt[KINO_GPU_SLOTS];
    uint64_t slot_gen[KINO_GPU_SLOTS];
    uint64_t slot_seq[KINO_GPU_SLOTS];
    int slot_vis_w[KINO_GPU_SLOTS];
    int slot_vis_h[KINO_GPU_SLOTS];
    int slot_full_range[KINO_GPU_SLOTS];
    int slot_colorspace[KINO_GPU_SLOTS];

    int refcount;
    KinoMutex lock;
} KinoGpuPool;

static void kino_gpu_pool_release_slot(KinoGpuPool *p, int i) {
    if (p->slot_handle[i]) {
        CloseHandle(p->slot_handle[i]);
        p->slot_handle[i] = NULL;
    }
    if (p->slot_km[i]) {
        IDXGIKeyedMutex_Release(p->slot_km[i]);
        p->slot_km[i] = NULL;
    }
    if (p->slot_tex[i]) {
        ID3D11Texture2D_Release(p->slot_tex[i]);
        p->slot_tex[i] = NULL;
    }
    p->slot_tex_w[i] = 0;
    p->slot_tex_h[i] = 0;
    p->slot_fmt[i] = DXGI_FORMAT_UNKNOWN;
}

static KinoGpuPool *kino_gpu_pool_create(AVBufferRef *hw_device_ctx, int out_w, int out_h) {
    if (!hw_device_ctx || out_w < 2 || out_h < 2) return NULL;
    AVHWDeviceContext *dev_ctx = (AVHWDeviceContext *)hw_device_ctx->data;
    AVD3D11VADeviceContext *d3d_ctx = (AVD3D11VADeviceContext *)dev_ctx->hwctx;
    if (!d3d_ctx || !d3d_ctx->device || !d3d_ctx->device_context) return NULL;

    KinoGpuPool *p = (KinoGpuPool *)calloc(1, sizeof(KinoGpuPool));
    if (!p) return NULL;
    p->hw_device_ctx = av_buffer_ref(hw_device_ctx);
    if (!p->hw_device_ctx) {
        free(p);
        return NULL;
    }
    p->device = d3d_ctx->device;
    p->ctx = d3d_ctx->device_context;
    p->pool_id = (uint64_t)(uint32_t)InterlockedIncrement(&g_kino_win_pool_seq);
    p->adapter_luid = kino_query_device_luid(p->device);
    p->out_w = out_w;
    p->out_h = out_h;
    p->refcount = 1;
    kino_mutex_init(&p->lock);

    KinoID3D10Multithread *mt = NULL;
    if (SUCCEEDED(ID3D11Device_QueryInterface(p->device, &KINO_IID_ID3D10Multithread, (void **)&mt)) && mt) {
        mt->lpVtbl->SetMultithreadProtected(mt, TRUE);
        mt->lpVtbl->Release(mt);
    }
    return p;
}

static int kino_classify_colorspace(enum AVColorSpace cs) {
    if (cs == AVCOL_SPC_BT470BG || cs == AVCOL_SPC_SMPTE170M) return 1; /* BT.601 */
    if (cs == AVCOL_SPC_BT2020_NCL || cs == AVCOL_SPC_BT2020_CL) return 2; /* BT.2020 */
    return 0; /* BT.709 default */
}

/* Copies one decoded D3D11VA texture-array slice (NV12 or P010) on the GPU into a
 * cross-device shared texture synchronized with IDXGIKeyedMutex (no VideoProcessorBlt). */
static int kino_gpu_pool_store_win(KinoGpuPool *p, AVFrame *frame, int slot) {
    if (!p || !frame || slot < 0 || slot >= KINO_GPU_SLOTS) return -1;
    ID3D11Texture2D *src_tex = (ID3D11Texture2D *)frame->data[0];
    UINT src_slice = (UINT)(intptr_t)frame->data[1];
    if (!src_tex || frame->width < 2 || frame->height < 2) return -1;

    D3D11_TEXTURE2D_DESC src_desc;
    memset(&src_desc, 0, sizeof(src_desc));
    ID3D11Texture2D_GetDesc(src_tex, &src_desc);
    if (src_desc.Format != DXGI_FORMAT_NV12 && src_desc.Format != DXGI_FORMAT_P010) {
        return -1;
    }
    if (src_desc.Width < (UINT)frame->width || src_desc.Height < (UINT)frame->height) {
        return -1;
    }
    if (src_slice >= src_desc.ArraySize) {
        return -1;
    }

    AVHWDeviceContext *dev_ctx = (AVHWDeviceContext *)p->hw_device_ctx->data;
    AVD3D11VADeviceContext *d3d_ctx = (AVD3D11VADeviceContext *)dev_ctx->hwctx;

    int need_alloc = (p->slot_tex[slot] == NULL ||
                      p->slot_tex_w[slot] != src_desc.Width ||
                      p->slot_tex_h[slot] != src_desc.Height ||
                      p->slot_fmt[slot] != src_desc.Format);

    ID3D11Texture2D *new_tex = NULL;
    IDXGIKeyedMutex *new_km = NULL;
    HANDLE new_handle = NULL;
    ID3D11Texture2D *old_tex = NULL;
    IDXGIKeyedMutex *old_km = NULL;
    HANDLE old_handle = NULL;

    if (d3d_ctx->lock) d3d_ctx->lock(d3d_ctx->lock_ctx);

    if (need_alloc) {
        D3D11_TEXTURE2D_DESC td;
        memset(&td, 0, sizeof(td));
        td.Width = src_desc.Width;
        td.Height = src_desc.Height;
        td.MipLevels = 1;
        td.ArraySize = 1;
        td.Format = src_desc.Format;
        td.SampleDesc.Count = 1;
        td.Usage = D3D11_USAGE_DEFAULT;
        td.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        td.MiscFlags = D3D11_RESOURCE_MISC_SHARED_NTHANDLE | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX;

        HRESULT hr = ID3D11Device_CreateTexture2D(p->device, &td, NULL, &new_tex);
        if (FAILED(hr) || !new_tex) {
            if (d3d_ctx->unlock) d3d_ctx->unlock(d3d_ctx->lock_ctx);
            return -1;
        }
        hr = ID3D11Texture2D_QueryInterface(new_tex, &KINO_IID_IDXGIKeyedMutex, (void **)&new_km);
        IDXGIResource1 *res1 = NULL;
        if (SUCCEEDED(hr) && new_km) {
            hr = ID3D11Texture2D_QueryInterface(new_tex, &KINO_IID_IDXGIResource1, (void **)&res1);
        }
        if (SUCCEEDED(hr) && res1) {
            hr = IDXGIResource1_CreateSharedHandle(
                res1, NULL, DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE, NULL, &new_handle
            );
            IDXGIResource1_Release(res1);
        }
        if (FAILED(hr) || !new_km || !new_handle) {
            if (new_handle) CloseHandle(new_handle);
            if (new_km) IDXGIKeyedMutex_Release(new_km);
            ID3D11Texture2D_Release(new_tex);
            if (d3d_ctx->unlock) d3d_ctx->unlock(d3d_ctx->lock_ctx);
            return -1;
        }
    }

    ID3D11Texture2D *dst_tex = need_alloc ? new_tex : p->slot_tex[slot];
    IDXGIKeyedMutex *dst_km = need_alloc ? new_km : p->slot_km[slot];

    HRESULT acq_hr = IDXGIKeyedMutex_AcquireSync(dst_km, 0, 500);
    if (acq_hr != S_OK) {
        if (d3d_ctx->unlock) d3d_ctx->unlock(d3d_ctx->lock_ctx);
        if (need_alloc) {
            CloseHandle(new_handle);
            IDXGIKeyedMutex_Release(new_km);
            ID3D11Texture2D_Release(new_tex);
        }
        return -1;
    }

    UINT src_sub = (src_desc.MipLevels > 0) ? (src_slice * src_desc.MipLevels) : src_slice;
    ID3D11DeviceContext_CopySubresourceRegion(
        p->ctx,
        (ID3D11Resource *)dst_tex,
        0, 0, 0, 0,
        (ID3D11Resource *)src_tex,
        src_sub,
        NULL
    );
    ID3D11DeviceContext_Flush(p->ctx);
    IDXGIKeyedMutex_ReleaseSync(dst_km, 0);

    if (d3d_ctx->unlock) d3d_ctx->unlock(d3d_ctx->lock_ctx);

    kino_mutex_lock(&p->lock);
    if (need_alloc) {
        old_tex = p->slot_tex[slot];
        old_km = p->slot_km[slot];
        old_handle = p->slot_handle[slot];
        p->slot_tex[slot] = new_tex;
        p->slot_km[slot] = new_km;
        p->slot_handle[slot] = new_handle;
        p->slot_tex_w[slot] = src_desc.Width;
        p->slot_tex_h[slot] = src_desc.Height;
        p->slot_fmt[slot] = src_desc.Format;
        p->slot_gen[slot]++;
    }
    p->slot_vis_w[slot] = frame->width;
    p->slot_vis_h[slot] = frame->height;
    p->slot_full_range[slot] = (frame->color_range == AVCOL_RANGE_JPEG) ? 1 : 0;
    p->slot_colorspace[slot] = kino_classify_colorspace(frame->colorspace);
    p->slot_seq[slot]++;
    kino_mutex_unlock(&p->lock);

    if (old_handle) CloseHandle(old_handle);
    if (old_km) IDXGIKeyedMutex_Release(old_km);
    if (old_tex) ID3D11Texture2D_Release(old_tex);
    return 0;
}

void kino_gpu_pool_retain(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_lock(&p->lock);
    p->refcount++;
    kino_mutex_unlock(&p->lock);
}

void kino_gpu_pool_lock(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_lock(&p->lock);
}

void kino_gpu_pool_unlock(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_unlock(&p->lock);
}

void kino_gpu_pool_release(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_lock(&p->lock);
    p->refcount--;
    int dead = (p->refcount <= 0);
    kino_mutex_unlock(&p->lock);
    if (!dead) return;

    AVD3D11VADeviceContext *d3d_ctx = NULL;
    if (p->hw_device_ctx) {
        AVHWDeviceContext *dev_ctx = (AVHWDeviceContext *)p->hw_device_ctx->data;
        d3d_ctx = (AVD3D11VADeviceContext *)dev_ctx->hwctx;
    }
    if (d3d_ctx && d3d_ctx->lock) {
        d3d_ctx->lock(d3d_ctx->lock_ctx);
    }
    if (p->ctx) {
        ID3D11DeviceContext_Flush(p->ctx);
    }
    for (int i = 0; i < KINO_GPU_SLOTS; i++) {
        kino_gpu_pool_release_slot(p, i);
    }
    if (d3d_ctx && d3d_ctx->unlock) {
        d3d_ctx->unlock(d3d_ctx->lock_ctx);
    }
    if (p->hw_device_ctx) av_buffer_unref(&p->hw_device_ctx);
    kino_mutex_destroy(&p->lock);
    free(p);
}

typedef struct {
    void *iosurface;
    int width;
    int height;
    int uv_width;
    int uv_height;
    int is_10bit;
    int is_full_range;
} KinoMacSurfaceDesc;

typedef struct {
    int width;
    int height;
    int is_10bit;
    int is_full_range;
    int y_fd;
    uint32_t y_fourcc;
    uint32_t y_offset;
    uint32_t y_pitch;
    uint64_t y_modifier;
    int uv_fd;
    uint32_t uv_fourcc;
    uint32_t uv_offset;
    uint32_t uv_pitch;
    uint64_t uv_modifier;
} KinoLinuxDmabufDesc;

int64_t kino_gpu_pool_adapter_luid(KinoGpuPool *p) {
    return p ? p->adapter_luid : 0;
}

void *kino_gpu_pool_device(KinoGpuPool *p) {
    return p ? (void *)p->device : NULL;
}

void *kino_gpu_pool_texture(KinoGpuPool *p, int slot) {
    if (!p || slot < 0 || slot >= KINO_GPU_SLOTS) return NULL;
    return (void *)p->slot_tex[slot];
}

int kino_gpu_pool_get_macos_surface(KinoGpuPool *p, int slot, KinoMacSurfaceDesc *out) {
    (void)p; (void)slot; (void)out;
    return -1;
}

int kino_gpu_pool_get_linux_dmabuf(KinoGpuPool *p, int slot, KinoLinuxDmabufDesc *out) {
    (void)p; (void)slot; (void)out;
    return -1;
}

/* Dedicated, single-threaded pure-3D D3D11 interop renderer owned by the GL thread.
 * Opens shared NV12/P010 slot textures from FFmpeg's decoder device and converts them
 * via HLSL pixel shader into a single RGBA8 texture registered with WGL_NV_DX_interop2. */
typedef struct {
    float y_clamp[4];
    float uv_clamp[4];
    float scale_uv[4];
    float yuv_range[4];
    float coeff_r[4];
    float coeff_g[4];
    float coeff_b[4];
} KinoWinShaderParams;

typedef struct {
    int64_t adapter_luid;
    ID3D11Device *device;
    ID3D11Device1 *dev1;
    ID3D11DeviceContext *ctx;
    ID3D11VertexShader *vs;
    ID3D11PixelShader *ps;
    ID3D11SamplerState *sampler;
    ID3D11Buffer *cbuf;
    ID3D11RasterizerState *rs_state;
    ID3D11BlendState *blend_state;
    ID3D11DepthStencilState *ds_state;

    ID3D11Texture2D *out_tex;
    ID3D11RenderTargetView *out_rtv;
    int out_w;
    int out_h;

    ID3D11Texture2D *opened_tex[KINO_GPU_SLOTS];
    IDXGIKeyedMutex *opened_km[KINO_GPU_SLOTS];
    ID3D11ShaderResourceView *srv_y[KINO_GPU_SLOTS];
    ID3D11ShaderResourceView *srv_uv[KINO_GPU_SLOTS];
    uint64_t cached_pool_id[KINO_GPU_SLOTS];
    uint64_t cached_gen[KINO_GPU_SLOTS];

    uint64_t last_pool_id;
    uint64_t last_gen;
    uint64_t last_seq;
    int last_slot;
} KinoWinInterop;

static void kino_win_interop_release_slot_cache(KinoWinInterop *w, int i) {
    if (w->srv_uv[i]) { ID3D11ShaderResourceView_Release(w->srv_uv[i]); w->srv_uv[i] = NULL; }
    if (w->srv_y[i]) { ID3D11ShaderResourceView_Release(w->srv_y[i]); w->srv_y[i] = NULL; }
    if (w->opened_km[i]) { IDXGIKeyedMutex_Release(w->opened_km[i]); w->opened_km[i] = NULL; }
    if (w->opened_tex[i]) { ID3D11Texture2D_Release(w->opened_tex[i]); w->opened_tex[i] = NULL; }
    w->cached_pool_id[i] = 0;
    w->cached_gen[i] = 0;
}

void kino_win_interop_release_slots(KinoWinInterop *w) {
    if (!w) return;
    for (int i = 0; i < KINO_GPU_SLOTS; i++) {
        kino_win_interop_release_slot_cache(w, i);
    }
    w->last_pool_id = 0;
    w->last_gen = 0;
    w->last_seq = 0;
    w->last_slot = -1;
}

void kino_win_interop_destroy(KinoWinInterop *w) {
    if (!w) return;
    if (w->ctx) ID3D11DeviceContext_Flush(w->ctx);
    kino_win_interop_release_slots(w);
    if (w->out_rtv) ID3D11RenderTargetView_Release(w->out_rtv);
    if (w->out_tex) ID3D11Texture2D_Release(w->out_tex);
    if (w->ds_state) ID3D11DepthStencilState_Release(w->ds_state);
    if (w->blend_state) ID3D11BlendState_Release(w->blend_state);
    if (w->rs_state) ID3D11RasterizerState_Release(w->rs_state);
    if (w->cbuf) ID3D11Buffer_Release(w->cbuf);
    if (w->sampler) ID3D11SamplerState_Release(w->sampler);
    if (w->ps) ID3D11PixelShader_Release(w->ps);
    if (w->vs) ID3D11VertexShader_Release(w->vs);
    if (w->dev1) ID3D11Device1_Release(w->dev1);
    if (w->ctx) ID3D11DeviceContext_Release(w->ctx);
    if (w->device) ID3D11Device_Release(w->device);
    free(w);
}

KinoWinInterop *kino_win_interop_create(int64_t adapter_luid) {
    static HMODULE g_h_d3d11 = NULL;
    static HMODULE g_h_dxgi = NULL;
    if (!g_h_d3d11) g_h_d3d11 = LoadLibraryA("d3d11.dll");
    if (!g_h_d3d11) return NULL;
    KinoFnD3D11CreateDevice fn_create_dev =
        (KinoFnD3D11CreateDevice)(void *)GetProcAddress(g_h_d3d11, "D3D11CreateDevice");
    if (!fn_create_dev) return NULL;

    IDXGIAdapter *matched_adapter = NULL;
    if (adapter_luid != 0) {
        if (!g_h_dxgi) g_h_dxgi = LoadLibraryA("dxgi.dll");
        if (g_h_dxgi) {
            KinoFnCreateDXGIFactory1 fn_factory =
                (KinoFnCreateDXGIFactory1)(void *)GetProcAddress(g_h_dxgi, "CreateDXGIFactory1");
            if (fn_factory) {
                IDXGIFactory1 *factory = NULL;
                if (SUCCEEDED(fn_factory(&KINO_IID_IDXGIFactory1, (void **)&factory)) && factory) {
                    for (UINT idx = 0; ; idx++) {
                        IDXGIAdapter *cand = NULL;
                        if (IDXGIFactory1_EnumAdapters(factory, idx, &cand) != S_OK || !cand) {
                            break;
                        }
                        DXGI_ADAPTER_DESC desc;
                        memset(&desc, 0, sizeof(desc));
                        if (SUCCEEDED(IDXGIAdapter_GetDesc(cand, &desc)) &&
                            kino_pack_luid(desc.AdapterLuid) == adapter_luid) {
                            matched_adapter = cand;
                            break;
                        }
                        IDXGIAdapter_Release(cand);
                    }
                    IDXGIFactory1_Release(factory);
                }
            }
        }
    }

    static const D3D_FEATURE_LEVEL levels[] = {
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0
    };
    ID3D11Device *dev = NULL;
    ID3D11DeviceContext *ctx = NULL;
    D3D_FEATURE_LEVEL out_fl = D3D_FEATURE_LEVEL_11_0;
    D3D_DRIVER_TYPE drv_type = matched_adapter ? D3D_DRIVER_TYPE_UNKNOWN : D3D_DRIVER_TYPE_HARDWARE;

    HRESULT hr = fn_create_dev(
        matched_adapter, drv_type, NULL, 0, levels, 4, D3D11_SDK_VERSION, &dev, &out_fl, &ctx
    );
    if (FAILED(hr) || !dev || !ctx) {
        /* Fallback to FL 11_0 list for environments that reject 11_1 */
        hr = fn_create_dev(
            matched_adapter, drv_type, NULL, 0, &levels[1], 3, D3D11_SDK_VERSION, &dev, &out_fl, &ctx
        );
    }
    if (matched_adapter) IDXGIAdapter_Release(matched_adapter);
    if (FAILED(hr) || !dev || !ctx) {
        if (ctx) ID3D11DeviceContext_Release(ctx);
        if (dev) ID3D11Device_Release(dev);
        return NULL;
    }

    KinoWinInterop *w = (KinoWinInterop *)calloc(1, sizeof(KinoWinInterop));
    if (!w) {
        ID3D11DeviceContext_Release(ctx);
        ID3D11Device_Release(dev);
        return NULL;
    }
    w->device = dev;
    w->ctx = ctx;
    w->adapter_luid = adapter_luid ? adapter_luid : kino_query_device_luid(dev);
    w->last_slot = -1;

    hr = ID3D11Device_QueryInterface(dev, &KINO_IID_ID3D11Device1, (void **)&w->dev1);
    if (FAILED(hr) || !w->dev1) goto fail;

    hr = ID3D11Device_CreateVertexShader(dev, KINO_D3D11_VS_BC, sizeof(KINO_D3D11_VS_BC), NULL, &w->vs);
    if (FAILED(hr) || !w->vs) goto fail;

    hr = ID3D11Device_CreatePixelShader(dev, KINO_D3D11_PS_BC, sizeof(KINO_D3D11_PS_BC), NULL, &w->ps);
    if (FAILED(hr) || !w->ps) goto fail;

    D3D11_SAMPLER_DESC sd;
    memset(&sd, 0, sizeof(sd));
    sd.Filter = D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT;
    sd.AddressU = D3D11_TEXTURE_ADDRESS_CLAMP;
    sd.AddressV = D3D11_TEXTURE_ADDRESS_CLAMP;
    sd.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
    sd.ComparisonFunc = D3D11_COMPARISON_NEVER;
    sd.MaxLOD = D3D11_FLOAT32_MAX;
    hr = ID3D11Device_CreateSamplerState(dev, &sd, &w->sampler);
    if (FAILED(hr) || !w->sampler) goto fail;

    D3D11_BUFFER_DESC bd;
    memset(&bd, 0, sizeof(bd));
    bd.ByteWidth = (UINT)sizeof(KinoWinShaderParams);
    bd.Usage = D3D11_USAGE_DEFAULT;
    bd.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    hr = ID3D11Device_CreateBuffer(dev, &bd, NULL, &w->cbuf);
    if (FAILED(hr) || !w->cbuf) goto fail;

    D3D11_RASTERIZER_DESC rd;
    memset(&rd, 0, sizeof(rd));
    rd.FillMode = D3D11_FILL_SOLID;
    rd.CullMode = D3D11_CULL_NONE;
    rd.DepthClipEnable = FALSE;
    hr = ID3D11Device_CreateRasterizerState(dev, &rd, &w->rs_state);
    if (FAILED(hr) || !w->rs_state) goto fail;

    D3D11_BLEND_DESC bld;
    memset(&bld, 0, sizeof(bld));
    bld.RenderTarget[0].BlendEnable = FALSE;
    bld.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL;
    hr = ID3D11Device_CreateBlendState(dev, &bld, &w->blend_state);
    if (FAILED(hr) || !w->blend_state) goto fail;

    D3D11_DEPTH_STENCIL_DESC dsd;
    memset(&dsd, 0, sizeof(dsd));
    dsd.DepthEnable = FALSE;
    dsd.StencilEnable = FALSE;
    hr = ID3D11Device_CreateDepthStencilState(dev, &dsd, &w->ds_state);
    if (FAILED(hr) || !w->ds_state) goto fail;

    return w;

fail:
    kino_win_interop_destroy(w);
    return NULL;
}

void *kino_win_interop_device(KinoWinInterop *w) {
    return w ? (void *)w->device : NULL;
}

int64_t kino_win_interop_luid(KinoWinInterop *w) {
    return w ? w->adapter_luid : 0;
}

void *kino_win_interop_output_texture(KinoWinInterop *w) {
    return w ? (void *)w->out_tex : NULL;
}

int kino_win_interop_needs_resize(KinoWinInterop *w, KinoGpuPool *pool, int *out_w, int *out_h) {
    if (!w || !pool) return -1;
    if (out_w) *out_w = pool->out_w;
    if (out_h) *out_h = pool->out_h;
    if (!w->out_tex || w->out_w != pool->out_w || w->out_h != pool->out_h) {
        return 1;
    }
    return 0;
}

int kino_win_interop_ensure_output(KinoWinInterop *w, int out_w, int out_h) {
    if (!w || out_w < 2 || out_h < 2) return -1;
    if (w->out_tex && w->out_w == out_w && w->out_h == out_h) return 0;

    if (w->out_rtv) { ID3D11RenderTargetView_Release(w->out_rtv); w->out_rtv = NULL; }
    if (w->out_tex) { ID3D11Texture2D_Release(w->out_tex); w->out_tex = NULL; }
    w->out_w = 0;
    w->out_h = 0;
    w->last_pool_id = 0;

    D3D11_TEXTURE2D_DESC td;
    memset(&td, 0, sizeof(td));
    td.Width = (UINT)out_w;
    td.Height = (UINT)out_h;
    td.MipLevels = 1;
    td.ArraySize = 1;
    td.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    td.SampleDesc.Count = 1;
    td.Usage = D3D11_USAGE_DEFAULT;
    td.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;

    HRESULT hr = ID3D11Device_CreateTexture2D(w->device, &td, NULL, &w->out_tex);
    if (FAILED(hr) || !w->out_tex) return -1;

    hr = ID3D11Device_CreateRenderTargetView(w->device, (ID3D11Resource *)w->out_tex, NULL, &w->out_rtv);
    if (FAILED(hr) || !w->out_rtv) {
        ID3D11Texture2D_Release(w->out_tex);
        w->out_tex = NULL;
        return -1;
    }

    w->out_w = out_w;
    w->out_h = out_h;
    return 0;
}

int kino_win_interop_convert(KinoWinInterop *w, KinoGpuPool *pool, int slot) {
    if (!w || !pool || !w->out_rtv || slot < 0 || slot >= KINO_GPU_SLOTS) return -1;

    kino_mutex_lock(&pool->lock);
    uint64_t pool_id = pool->pool_id;
    uint64_t slot_gen = pool->slot_gen[slot];
    uint64_t slot_seq = pool->slot_seq[slot];
    HANDLE nt_handle = pool->slot_handle[slot];
    UINT tex_w = pool->slot_tex_w[slot];
    UINT tex_h = pool->slot_tex_h[slot];
    DXGI_FORMAT fmt = pool->slot_fmt[slot];
    int vis_w = pool->slot_vis_w[slot];
    int vis_h = pool->slot_vis_h[slot];
    int full_range = pool->slot_full_range[slot];
    int colorspace = pool->slot_colorspace[slot];

    if (!nt_handle || tex_w < 2 || tex_h < 2 || vis_w < 2 || vis_h < 2 ||
        (fmt != DXGI_FORMAT_NV12 && fmt != DXGI_FORMAT_P010)) {
        kino_mutex_unlock(&pool->lock);
        return -1;
    }

    if (w->last_pool_id == pool_id && w->last_slot == slot &&
        w->last_gen == slot_gen && w->last_seq == slot_seq) {
        kino_mutex_unlock(&pool->lock);
        return 0;
    }

    if (w->cached_pool_id[slot] != pool_id || w->cached_gen[slot] != slot_gen ||
        !w->opened_tex[slot] || !w->opened_km[slot] || !w->srv_y[slot] || !w->srv_uv[slot]) {
        kino_win_interop_release_slot_cache(w, slot);

        ID3D11Texture2D *tex = NULL;
        HRESULT hr = ID3D11Device1_OpenSharedResource1(
            w->dev1, nt_handle, &KINO_IID_ID3D11Texture2D, (void **)&tex
        );
        if (FAILED(hr) || !tex) {
            kino_mutex_unlock(&pool->lock);
            return -1;
        }
        IDXGIKeyedMutex *km = NULL;
        hr = ID3D11Texture2D_QueryInterface(tex, &KINO_IID_IDXGIKeyedMutex, (void **)&km);
        if (FAILED(hr) || !km) {
            ID3D11Texture2D_Release(tex);
            kino_mutex_unlock(&pool->lock);
            return -1;
        }

        D3D11_SHADER_RESOURCE_VIEW_DESC y_desc;
        memset(&y_desc, 0, sizeof(y_desc));
        y_desc.Format = (fmt == DXGI_FORMAT_P010) ? DXGI_FORMAT_R16_UNORM : DXGI_FORMAT_R8_UNORM;
        y_desc.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2D;
        y_desc.Texture2D.MipLevels = 1;

        D3D11_SHADER_RESOURCE_VIEW_DESC uv_desc;
        memset(&uv_desc, 0, sizeof(uv_desc));
        uv_desc.Format = (fmt == DXGI_FORMAT_P010) ? DXGI_FORMAT_R16G16_UNORM : DXGI_FORMAT_R8G8_UNORM;
        uv_desc.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2D;
        uv_desc.Texture2D.MipLevels = 1;

        ID3D11ShaderResourceView *sy = NULL;
        ID3D11ShaderResourceView *suv = NULL;
        hr = ID3D11Device_CreateShaderResourceView(w->device, (ID3D11Resource *)tex, &y_desc, &sy);
        if (SUCCEEDED(hr) && sy) {
            hr = ID3D11Device_CreateShaderResourceView(w->device, (ID3D11Resource *)tex, &uv_desc, &suv);
        }
        if (FAILED(hr) || !sy || !suv) {
            if (suv) ID3D11ShaderResourceView_Release(suv);
            if (sy) ID3D11ShaderResourceView_Release(sy);
            IDXGIKeyedMutex_Release(km);
            ID3D11Texture2D_Release(tex);
            kino_mutex_unlock(&pool->lock);
            return -1;
        }

        w->opened_tex[slot] = tex;
        w->opened_km[slot] = km;
        w->srv_y[slot] = sy;
        w->srv_uv[slot] = suv;
        w->cached_pool_id[slot] = pool_id;
        w->cached_gen[slot] = slot_gen;
    }
    kino_mutex_unlock(&pool->lock);

    KinoWinShaderParams params;
    memset(&params, 0, sizeof(params));
    float f_tw = (float)tex_w;
    float f_th = (float)tex_h;
    float f_vw = (float)vis_w;
    float f_vh = (float)vis_h;
    float f_uv_tw = (float)(tex_w / 2 > 0 ? tex_w / 2 : 1);
    float f_uv_th = (float)(tex_h / 2 > 0 ? tex_h / 2 : 1);
    float f_uv_vw = (float)((vis_w + 1) / 2 > 0 ? (vis_w + 1) / 2 : 1);
    float f_uv_vh = (float)((vis_h + 1) / 2 > 0 ? (vis_h + 1) / 2 : 1);

    params.y_clamp[0] = 0.5f / f_tw;
    params.y_clamp[1] = 0.5f / f_th;
    params.y_clamp[2] = (f_vw - 0.5f) / f_tw;
    params.y_clamp[3] = (f_vh - 0.5f) / f_th;

    params.uv_clamp[0] = 0.5f / f_uv_tw;
    params.uv_clamp[1] = 0.5f / f_uv_th;
    params.uv_clamp[2] = (f_uv_vw - 0.5f) / f_uv_tw;
    params.uv_clamp[3] = (f_uv_vh - 0.5f) / f_uv_th;

    params.scale_uv[0] = f_vw / f_tw;
    params.scale_uv[1] = f_vh / f_th;

    if (fmt == DXGI_FORMAT_P010) {
        if (full_range) {
            params.yuv_range[0] = 0.0f;
            params.yuv_range[1] = 65535.0f / 65472.0f;
            params.yuv_range[2] = 32768.0f / 65535.0f;
            params.yuv_range[3] = 65535.0f / 65472.0f;
        } else {
            params.yuv_range[0] = 4096.0f / 65535.0f;
            params.yuv_range[1] = 65535.0f / 56064.0f;
            params.yuv_range[2] = 32768.0f / 65535.0f;
            params.yuv_range[3] = 65535.0f / 57344.0f;
        }
    } else {
        if (full_range) {
            params.yuv_range[0] = 0.0f;
            params.yuv_range[1] = 1.0f;
            params.yuv_range[2] = 128.0f / 255.0f;
            params.yuv_range[3] = 1.0f;
        } else {
            params.yuv_range[0] = 16.0f / 255.0f;
            params.yuv_range[1] = 255.0f / 219.0f;
            params.yuv_range[2] = 128.0f / 255.0f;
            params.yuv_range[3] = 255.0f / 224.0f;
        }
    }

    if (colorspace == 1) {
        /* BT.601 */
        params.coeff_r[2] = 1.4020f;
        params.coeff_g[1] = -0.344136f;
        params.coeff_g[2] = -0.714136f;
        params.coeff_b[1] = 1.7720f;
    } else if (colorspace == 2) {
        /* BT.2020 */
        params.coeff_r[2] = 1.4746f;
        params.coeff_g[1] = -0.164553f;
        params.coeff_g[2] = -0.571353f;
        params.coeff_b[1] = 1.8814f;
    } else {
        /* BT.709 */
        params.coeff_r[2] = 1.5748f;
        params.coeff_g[1] = -0.1873f;
        params.coeff_g[2] = -0.4681f;
        params.coeff_b[1] = 1.8556f;
    }

    HRESULT acq_hr = IDXGIKeyedMutex_AcquireSync(w->opened_km[slot], 0, 500);
    if (acq_hr != S_OK) {
        return -1;
    }

    ID3D11DeviceContext_UpdateSubresource(w->ctx, (ID3D11Resource *)w->cbuf, 0, NULL, &params, 0, 0);

    D3D11_VIEWPORT vp;
    vp.TopLeftX = 0.0f;
    vp.TopLeftY = 0.0f;
    vp.Width = (float)w->out_w;
    vp.Height = (float)w->out_h;
    vp.MinDepth = 0.0f;
    vp.MaxDepth = 1.0f;

    ID3D11ShaderResourceView *srvs[2] = { w->srv_y[slot], w->srv_uv[slot] };
    ID3D11ShaderResourceView *null_srvs[2] = { NULL, NULL };
    ID3D11RenderTargetView *null_rtv = NULL;
    float blend_factor[4] = { 0.0f, 0.0f, 0.0f, 0.0f };

    ID3D11DeviceContext_IASetInputLayout(w->ctx, NULL);
    ID3D11DeviceContext_IASetPrimitiveTopology(w->ctx, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    ID3D11DeviceContext_VSSetShader(w->ctx, w->vs, NULL, 0);
    ID3D11DeviceContext_PSSetShader(w->ctx, w->ps, NULL, 0);
    ID3D11DeviceContext_PSSetConstantBuffers(w->ctx, 0, 1, &w->cbuf);
    ID3D11DeviceContext_PSSetSamplers(w->ctx, 0, 1, &w->sampler);
    ID3D11DeviceContext_PSSetShaderResources(w->ctx, 0, 2, srvs);
    ID3D11DeviceContext_RSSetState(w->ctx, w->rs_state);
    ID3D11DeviceContext_RSSetViewports(w->ctx, 1, &vp);
    ID3D11DeviceContext_OMSetBlendState(w->ctx, w->blend_state, blend_factor, 0xFFFFFFFF);
    ID3D11DeviceContext_OMSetDepthStencilState(w->ctx, w->ds_state, 0);
    ID3D11DeviceContext_OMSetRenderTargets(w->ctx, 1, &w->out_rtv, NULL);
    ID3D11DeviceContext_Draw(w->ctx, 3, 0);
    ID3D11DeviceContext_PSSetShaderResources(w->ctx, 0, 2, null_srvs);
    ID3D11DeviceContext_OMSetRenderTargets(w->ctx, 1, &null_rtv, NULL);
    ID3D11DeviceContext_Flush(w->ctx);

    IDXGIKeyedMutex_ReleaseSync(w->opened_km[slot], 0);

    w->last_pool_id = pool_id;
    w->last_slot = slot;
    w->last_gen = slot_gen;
    w->last_seq = slot_seq;
    return 0;
}
#elif defined(__APPLE__)
typedef struct {
    void *iosurface;
    int width;
    int height;
    int uv_width;
    int uv_height;
    int is_10bit;
    int is_full_range;
} KinoMacSurfaceDesc;

typedef struct {
    int width;
    int height;
    int is_10bit;
    int is_full_range;
    int y_fd;
    uint32_t y_fourcc;
    uint32_t y_offset;
    uint32_t y_pitch;
    uint64_t y_modifier;
    int uv_fd;
    uint32_t uv_fourcc;
    uint32_t uv_offset;
    uint32_t uv_pitch;
    uint64_t uv_modifier;
} KinoLinuxDmabufDesc;

typedef struct {
    AVFrame *slot_frames[KINO_GPU_SLOTS];
    KinoMacSurfaceDesc slot_desc[KINO_GPU_SLOTS];
    int refcount;
    KinoMutex lock;
} KinoGpuPool;

static KinoGpuPool *kino_gpu_pool_create_macos(void) {
    KinoGpuPool *p = (KinoGpuPool *)calloc(1, sizeof(KinoGpuPool));
    if (!p) return NULL;
    for (int i = 0; i < KINO_GPU_SLOTS; i++) {
        p->slot_frames[i] = av_frame_alloc();
        if (!p->slot_frames[i]) {
            for (int j = 0; j < i; j++) av_frame_free(&p->slot_frames[j]);
            free(p);
            return NULL;
        }
    }
    p->refcount = 1;
    kino_mutex_init(&p->lock);
    return p;
}

static int kino_gpu_pool_store_macos(KinoGpuPool *p, AVFrame *frame, int slot) {
    if (!p || !frame || slot < 0 || slot >= KINO_GPU_SLOTS) return -1;
    CVPixelBufferRef pixbuf = (CVPixelBufferRef)frame->data[3];
    if (!pixbuf) return -1;

    IOSurfaceRef surface = CVPixelBufferGetIOSurface(pixbuf);
    if (!surface || IOSurfaceGetPlaneCount(surface) < 2) return -1;

    OSType pix_fmt = CVPixelBufferGetPixelFormatType(pixbuf);
    int is_10bit = 0;
    int is_full_range = 0;
    if (pix_fmt == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) {
        is_10bit = 0;
        is_full_range = 0;
    } else if (pix_fmt == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) {
        is_10bit = 0;
        is_full_range = 1;
    } else if (pix_fmt == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange) {
        is_10bit = 1;
        is_full_range = 0;
    } else if (pix_fmt == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange) {
        is_10bit = 1;
        is_full_range = 1;
    } else {
        return -1;
    }

    int y_w = (int)IOSurfaceGetWidthOfPlane(surface, 0);
    int y_h = (int)IOSurfaceGetHeightOfPlane(surface, 0);
    int uv_w = (int)IOSurfaceGetWidthOfPlane(surface, 1);
    int uv_h = (int)IOSurfaceGetHeightOfPlane(surface, 1);
    if (y_w < 2 || y_h < 2 || uv_w < 1 || uv_h < 1) return -1;

    kino_mutex_lock(&p->lock);
    av_frame_unref(p->slot_frames[slot]);
    av_frame_move_ref(p->slot_frames[slot], frame);
    p->slot_desc[slot].iosurface = (void *)surface;
    p->slot_desc[slot].width = y_w;
    p->slot_desc[slot].height = y_h;
    p->slot_desc[slot].uv_width = uv_w;
    p->slot_desc[slot].uv_height = uv_h;
    p->slot_desc[slot].is_10bit = is_10bit;
    p->slot_desc[slot].is_full_range = is_full_range;
    kino_mutex_unlock(&p->lock);
    return 0;
}

void kino_gpu_pool_retain(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_lock(&p->lock);
    p->refcount++;
    kino_mutex_unlock(&p->lock);
}

void kino_gpu_pool_lock(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_lock(&p->lock);
}

void kino_gpu_pool_unlock(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_unlock(&p->lock);
}

void kino_gpu_pool_release(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_lock(&p->lock);
    p->refcount--;
    int dead = (p->refcount <= 0);
    kino_mutex_unlock(&p->lock);
    if (!dead) return;

    for (int i = 0; i < KINO_GPU_SLOTS; i++) {
        if (p->slot_frames[i]) av_frame_free(&p->slot_frames[i]);
    }
    kino_mutex_destroy(&p->lock);
    free(p);
}

void *kino_gpu_pool_device(KinoGpuPool *p) { (void)p; return NULL; }
void *kino_gpu_pool_texture(KinoGpuPool *p, int slot) { (void)p; (void)slot; return NULL; }

int kino_gpu_pool_get_macos_surface(KinoGpuPool *p, int slot, KinoMacSurfaceDesc *out) {
    if (!p || !out || slot < 0 || slot >= KINO_GPU_SLOTS) return -1;
    if (!p->slot_desc[slot].iosurface) return -1;
    *out = p->slot_desc[slot];
    return 0;
}

int kino_gpu_pool_get_linux_dmabuf(KinoGpuPool *p, int slot, KinoLinuxDmabufDesc *out) {
    (void)p; (void)slot; (void)out;
    return -1;
}
#else
#define KINO_FOURCC(a, b, c, d) \
    ((uint32_t)(a) | ((uint32_t)(b) << 8) | ((uint32_t)(c) << 16) | ((uint32_t)(d) << 24))
#define KINO_DRM_FORMAT_R8     KINO_FOURCC('R', '8', ' ', ' ')
#define KINO_DRM_FORMAT_GR88   KINO_FOURCC('G', 'R', '8', '8')
#define KINO_DRM_FORMAT_R16    KINO_FOURCC('R', '1', '6', ' ')
#define KINO_DRM_FORMAT_GR1616 KINO_FOURCC('G', 'R', '3', '2')
#define KINO_DRM_FORMAT_NV12   KINO_FOURCC('N', 'V', '1', '2')
#define KINO_DRM_FORMAT_P010   KINO_FOURCC('P', '0', '1', '0')

typedef struct {
    void *iosurface;
    int width;
    int height;
    int uv_width;
    int uv_height;
    int is_10bit;
    int is_full_range;
} KinoMacSurfaceDesc;

typedef struct {
    int width;
    int height;
    int is_10bit;
    int is_full_range;
    int y_fd;
    uint32_t y_fourcc;
    uint32_t y_offset;
    uint32_t y_pitch;
    uint64_t y_modifier;
    int uv_fd;
    uint32_t uv_fourcc;
    uint32_t uv_offset;
    uint32_t uv_pitch;
    uint64_t uv_modifier;
} KinoLinuxDmabufDesc;

typedef struct {
    AVFrame *slot_frames[KINO_GPU_SLOTS];
    KinoLinuxDmabufDesc slot_desc[KINO_GPU_SLOTS];
    int refcount;
    KinoMutex lock;
} KinoGpuPool;

static KinoGpuPool *kino_gpu_pool_create_linux(void) {
    KinoGpuPool *p = (KinoGpuPool *)calloc(1, sizeof(KinoGpuPool));
    if (!p) return NULL;
    for (int i = 0; i < KINO_GPU_SLOTS; i++) {
        p->slot_frames[i] = av_frame_alloc();
        if (!p->slot_frames[i]) {
            for (int j = 0; j < i; j++) av_frame_free(&p->slot_frames[j]);
            free(p);
            return NULL;
        }
        p->slot_desc[i].y_fd = -1;
        p->slot_desc[i].uv_fd = -1;
    }
    p->refcount = 1;
    kino_mutex_init(&p->lock);
    return p;
}

static int extract_drm_dmabuf_desc(
    const AVDRMFrameDescriptor *desc,
    int width,
    int height,
    int is_full_range,
    KinoLinuxDmabufDesc *out
) {
    if (!desc || !out || width < 2 || height < 2) return -1;
    if (desc->nb_objects < 1 || desc->nb_layers < 1) return -1;

    memset(out, 0, sizeof(*out));
    out->width = width;
    out->height = height;
    out->is_full_range = is_full_range ? 1 : 0;
    out->y_fd = -1;
    out->uv_fd = -1;

    if (desc->nb_layers >= 2 &&
        desc->layers[0].nb_planes >= 1 &&
        desc->layers[1].nb_planes >= 1) {
        uint32_t f0 = desc->layers[0].format;
        uint32_t f1 = desc->layers[1].format;
        if (f0 == KINO_DRM_FORMAT_R8 && f1 == KINO_DRM_FORMAT_GR88) {
            out->is_10bit = 0;
        } else if (f0 == KINO_DRM_FORMAT_R16 && f1 == KINO_DRM_FORMAT_GR1616) {
            out->is_10bit = 1;
        } else {
            return -1;
        }
        const AVDRMPlaneDescriptor *py = &desc->layers[0].planes[0];
        const AVDRMPlaneDescriptor *puv = &desc->layers[1].planes[0];
        if (py->object_index < 0 || py->object_index >= desc->nb_objects ||
            puv->object_index < 0 || puv->object_index >= desc->nb_objects) {
            return -1;
        }
        const AVDRMObjectDescriptor *oy = &desc->objects[py->object_index];
        const AVDRMObjectDescriptor *ouv = &desc->objects[puv->object_index];
        if (oy->fd < 0 || ouv->fd < 0) return -1;

        out->y_fd = oy->fd;
        out->y_fourcc = f0;
        out->y_offset = (uint32_t)py->offset;
        out->y_pitch = (uint32_t)py->pitch;
        out->y_modifier = oy->format_modifier;

        out->uv_fd = ouv->fd;
        out->uv_fourcc = f1;
        out->uv_offset = (uint32_t)puv->offset;
        out->uv_pitch = (uint32_t)puv->pitch;
        out->uv_modifier = ouv->format_modifier;
        return 0;
    }

    if (desc->nb_layers == 1 && desc->layers[0].nb_planes >= 2) {
        uint32_t fmt = desc->layers[0].format;
        uint32_t y_fourcc = 0;
        uint32_t uv_fourcc = 0;
        if (fmt == KINO_DRM_FORMAT_NV12) {
            out->is_10bit = 0;
            y_fourcc = KINO_DRM_FORMAT_R8;
            uv_fourcc = KINO_DRM_FORMAT_GR88;
        } else if (fmt == KINO_DRM_FORMAT_P010) {
            out->is_10bit = 1;
            y_fourcc = KINO_DRM_FORMAT_R16;
            uv_fourcc = KINO_DRM_FORMAT_GR1616;
        } else {
            return -1;
        }
        const AVDRMPlaneDescriptor *py = &desc->layers[0].planes[0];
        const AVDRMPlaneDescriptor *puv = &desc->layers[0].planes[1];
        if (py->object_index < 0 || py->object_index >= desc->nb_objects ||
            puv->object_index < 0 || puv->object_index >= desc->nb_objects) {
            return -1;
        }
        const AVDRMObjectDescriptor *oy = &desc->objects[py->object_index];
        const AVDRMObjectDescriptor *ouv = &desc->objects[puv->object_index];
        if (oy->fd < 0 || ouv->fd < 0) return -1;

        out->y_fd = oy->fd;
        out->y_fourcc = y_fourcc;
        out->y_offset = (uint32_t)py->offset;
        out->y_pitch = (uint32_t)py->pitch;
        out->y_modifier = oy->format_modifier;

        out->uv_fd = ouv->fd;
        out->uv_fourcc = uv_fourcc;
        out->uv_offset = (uint32_t)puv->offset;
        out->uv_pitch = (uint32_t)puv->pitch;
        out->uv_modifier = ouv->format_modifier;
        return 0;
    }

    return -1;
}

static int kino_gpu_pool_store_linux(KinoGpuPool *p, AVFrame *frame, int slot) {
    if (!p || !frame || slot < 0 || slot >= KINO_GPU_SLOTS) return -1;

    int is_full_range = (frame->color_range == AVCOL_RANGE_JPEG) ? 1 : 0;
    AVFrame *drm_frame = av_frame_alloc();
    if (!drm_frame) return -1;

    int moved_src = 0;
    if (frame->format == AV_PIX_FMT_DRM_PRIME) {
        av_frame_move_ref(drm_frame, frame);
        moved_src = 1;
    } else if (frame->format == AV_PIX_FMT_VAAPI) {
        drm_frame->format = AV_PIX_FMT_DRM_PRIME;
        int map_rc = av_hwframe_map(drm_frame, frame, AV_HWFRAME_MAP_READ | AV_HWFRAME_MAP_DIRECT);
        if (map_rc < 0) {
            av_frame_unref(drm_frame);
            drm_frame->format = AV_PIX_FMT_DRM_PRIME;
            map_rc = av_hwframe_map(drm_frame, frame, AV_HWFRAME_MAP_READ);
        }
        if (map_rc < 0) {
            av_frame_free(&drm_frame);
            return -1;
        }
        drm_frame->width = frame->width;
        drm_frame->height = frame->height;
    } else {
        av_frame_free(&drm_frame);
        return -1;
    }

    const AVDRMFrameDescriptor *desc = (const AVDRMFrameDescriptor *)drm_frame->data[0];
    KinoLinuxDmabufDesc parsed;
    if (extract_drm_dmabuf_desc(desc, drm_frame->width, drm_frame->height, is_full_range, &parsed) < 0) {
        if (moved_src) {
            av_frame_move_ref(frame, drm_frame);
        }
        av_frame_free(&drm_frame);
        return -1;
    }

    kino_mutex_lock(&p->lock);
    av_frame_unref(p->slot_frames[slot]);
    av_frame_move_ref(p->slot_frames[slot], drm_frame);
    p->slot_desc[slot] = parsed;
    kino_mutex_unlock(&p->lock);

    av_frame_free(&drm_frame);
    av_frame_unref(frame);
    return 0;
}

void kino_gpu_pool_retain(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_lock(&p->lock);
    p->refcount++;
    kino_mutex_unlock(&p->lock);
}

void kino_gpu_pool_lock(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_lock(&p->lock);
}

void kino_gpu_pool_unlock(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_unlock(&p->lock);
}

void kino_gpu_pool_release(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_lock(&p->lock);
    p->refcount--;
    int dead = (p->refcount <= 0);
    kino_mutex_unlock(&p->lock);
    if (!dead) return;

    for (int i = 0; i < KINO_GPU_SLOTS; i++) {
        if (p->slot_frames[i]) av_frame_free(&p->slot_frames[i]);
    }
    kino_mutex_destroy(&p->lock);
    free(p);
}

void *kino_gpu_pool_device(KinoGpuPool *p) { (void)p; return NULL; }
void *kino_gpu_pool_texture(KinoGpuPool *p, int slot) { (void)p; (void)slot; return NULL; }

int kino_gpu_pool_get_macos_surface(KinoGpuPool *p, int slot, KinoMacSurfaceDesc *out) {
    (void)p; (void)slot; (void)out;
    return -1;
}

int kino_gpu_pool_get_linux_dmabuf(KinoGpuPool *p, int slot, KinoLinuxDmabufDesc *out) {
    if (!p || !out || slot < 0 || slot >= KINO_GPU_SLOTS) return -1;
    if (p->slot_desc[slot].y_fd < 0 || p->slot_desc[slot].uv_fd < 0) return -1;
    *out = p->slot_desc[slot];
    return 0;
}
#endif

/* ==================== VIDEO DECODER (Cross-platform HW + NV12 fallback) ==================== */

typedef struct {
    KinoDemuxer *demux;
    AVCodecContext *codec;
    AVBufferRef *hw_device_ctx;
    enum AVHWDeviceType hw_device_type;
    enum AVPixelFormat hw_pix_fmt;
    const char *hw_backend_name;
    KinoGpuPool *gpu_pool;
    struct SwsContext *sws;
    AVPacket *pkt;
    AVFrame *frame;
    AVFrame *sw_frame;
    int stream_idx;
    int out_w;
    int out_h;
    int hw_active;
    int gpu_out_enabled;
    int has_pending_sw;
    double pending_sw_pts;
    int eof_sent;
    double time_base;
    double start_secs;
    double last_pts;
    double fallback_frame_dur;
} KinoVideoCtx;

static int find_hw_pix_fmt(
    const AVCodec *dec,
    enum AVHWDeviceType dev_type,
    enum AVPixelFormat *out_fmt
) {
    for (int i = 0; ; i++) {
        const AVCodecHWConfig *cfg = avcodec_get_hw_config(dec, i);
        if (!cfg) {
            return 0;
        }
        if ((cfg->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX) &&
            cfg->device_type == dev_type) {
            *out_fmt = cfg->pix_fmt;
            return 1;
        }
    }
}

static enum AVPixelFormat get_hw_format(AVCodecContext *ctx, const enum AVPixelFormat *pix_fmts) {
    KinoVideoCtx *v = (KinoVideoCtx *)ctx->opaque;
    if (v && v->hw_pix_fmt != AV_PIX_FMT_NONE) {
        for (const enum AVPixelFormat *p = pix_fmts; *p != AV_PIX_FMT_NONE; p++) {
            if (*p == v->hw_pix_fmt) {
                return *p;
            }
        }
        v->hw_active = 0;
    }
    for (const enum AVPixelFormat *p = pix_fmts; *p != AV_PIX_FMT_NONE; p++) {
        const AVPixFmtDescriptor *desc = av_pix_fmt_desc_get(*p);
        if (desc && !(desc->flags & AV_PIX_FMT_FLAG_HWACCEL)) {
            return *p;
        }
    }
    return pix_fmts[0];
}

static int open_video_codec(KinoVideoCtx *v, const AVCodec *dec, AVCodecParameters *par, int try_hw) {
    AVCodecContext *c = avcodec_alloc_context3(dec);
    if (!c) return AVERROR(ENOMEM);

    int ret = avcodec_parameters_to_context(c, par);
    if (ret < 0) {
        avcodec_free_context(&c);
        return ret;
    }

    v->hw_active = 0;
    v->hw_device_type = AV_HWDEVICE_TYPE_NONE;
    v->hw_pix_fmt = AV_PIX_FMT_NONE;
    v->hw_backend_name = NULL;

    if (try_hw) {
        static const char *const HW_CANDIDATES[] = {
#if defined(_WIN32)
            "d3d11va",
            "dxva2",
#elif defined(__APPLE__)
            "videotoolbox",
#else
            "vaapi",
            "cuda",
            "vdpau",
            "drm",
#endif
        };
        const size_t n_candidates = sizeof(HW_CANDIDATES) / sizeof(HW_CANDIDATES[0]);
        for (size_t i = 0; i < n_candidates; i++) {
            enum AVHWDeviceType dev_type = av_hwdevice_find_type_by_name(HW_CANDIDATES[i]);
            if (dev_type == AV_HWDEVICE_TYPE_NONE) {
                continue;
            }
            enum AVPixelFormat pix_fmt = AV_PIX_FMT_NONE;
            if (!find_hw_pix_fmt(dec, dev_type, &pix_fmt)) {
                continue;
            }
            AVBufferRef *hw = NULL;
            if (av_hwdevice_ctx_create(&hw, dev_type, NULL, NULL, 0) == 0 && hw) {
                c->opaque = v;
                c->hw_device_ctx = av_buffer_ref(hw);
                c->get_format = get_hw_format;
                c->extra_hw_frames = KINO_GPU_SLOTS + 2;
                v->hw_device_ctx = hw;
                v->hw_device_type = dev_type;
                v->hw_pix_fmt = pix_fmt;
                v->hw_backend_name = HW_CANDIDATES[i];
                v->hw_active = 1;
                break;
            }
        }
    }

    if (v->hw_active) {
        c->thread_count = 1;
    } else {
        int64_t pixels = (int64_t)v->out_w * (int64_t)v->out_h;
        c->thread_count = (pixels > 1920LL * 1080LL) ? 2 : 1;
        if (c->thread_count == 1) {
            c->thread_type = FF_THREAD_SLICE;
        }
    }

    ret = avcodec_open2(c, dec, NULL);
    if (ret < 0) {
        avcodec_free_context(&c);
        av_buffer_unref(&v->hw_device_ctx);
        v->hw_active = 0;
        v->hw_device_type = AV_HWDEVICE_TYPE_NONE;
        v->hw_pix_fmt = AV_PIX_FMT_NONE;
        v->hw_backend_name = NULL;
        return ret;
    }

    v->codec = c;
    return 0;
}

KinoVideoCtx *kino_video_open_shared(
    KinoDemuxer *demux,
    double start_secs,
    int out_w,
    int out_h,
    int use_hw,
    int enable_gpu_out,
    char *err_buf,
    int err_len
) {
    if (!demux || demux->video_stream_idx < 0) {
        copy_str(err_buf, (size_t)err_len, "No video stream found");
        return NULL;
    }

    KinoVideoCtx *v = (KinoVideoCtx *)calloc(1, sizeof(KinoVideoCtx));
    if (!v) return NULL;
    v->stream_idx = demux->video_stream_idx;
    v->out_w = out_w;
    v->out_h = out_h;
    v->start_secs = start_secs > 0.001 ? start_secs : 0.0;
    v->last_pts = v->start_secs;

    AVStream *st = demux->fmt->streams[v->stream_idx];
    const AVCodec *dec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!dec) {
        copy_str(err_buf, (size_t)err_len, "Unsupported video codec");
        free(v);
        return NULL;
    }

    int ret = open_video_codec(v, dec, st->codecpar, use_hw);
    if (ret < 0 && use_hw) {
        ret = open_video_codec(v, dec, st->codecpar, 0);
    }
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open video decoder", ret);
        free(v);
        return NULL;
    }

#ifdef _WIN32
    if (enable_gpu_out && v->hw_active && v->hw_device_ctx &&
        v->hw_device_type == AV_HWDEVICE_TYPE_D3D11VA &&
        v->hw_pix_fmt == AV_PIX_FMT_D3D11) {
        v->gpu_pool = kino_gpu_pool_create(v->hw_device_ctx, out_w, out_h);
        if (v->gpu_pool) {
            v->gpu_out_enabled = 1;
        }
    }
#elif defined(__APPLE__)
    if (enable_gpu_out && v->hw_active && v->hw_device_ctx &&
        v->hw_device_type == AV_HWDEVICE_TYPE_VIDEOTOOLBOX &&
        v->hw_pix_fmt == AV_PIX_FMT_VIDEOTOOLBOX) {
        v->gpu_pool = kino_gpu_pool_create_macos();
        if (v->gpu_pool) {
            v->gpu_out_enabled = 1;
        }
    }
#else
    if (enable_gpu_out && v->hw_active && v->hw_device_ctx &&
        (v->hw_pix_fmt == AV_PIX_FMT_VAAPI || v->hw_pix_fmt == AV_PIX_FMT_DRM_PRIME)) {
        v->gpu_pool = kino_gpu_pool_create_linux();
        if (v->gpu_pool) {
            v->gpu_out_enabled = 1;
        }
    }
#endif

    v->time_base = av_q2d(st->time_base);
    double fps = pick_fps(st->avg_frame_rate);
    if (fps <= 0.0) fps = pick_fps(st->r_frame_rate);
    if (fps <= 0.0) fps = 30.0;
    v->fallback_frame_dur = 1.0 / fps;

    v->pkt = av_packet_alloc();
    v->frame = av_frame_alloc();
    if (!v->pkt || !v->frame) {
        copy_str(err_buf, (size_t)err_len, "Out of memory allocating video buffers");
        if (v->pkt) av_packet_free(&v->pkt);
        if (v->frame) av_frame_free(&v->frame);
        if (v->gpu_pool) kino_gpu_pool_release(v->gpu_pool);
        avcodec_free_context(&v->codec);
        av_buffer_unref(&v->hw_device_ctx);
        free(v);
        return NULL;
    }

    kino_demuxer_retain(demux);
    v->demux = demux;
    return v;
}

KinoVideoCtx *kino_video_open(
    const char *path,
    double start_secs,
    int out_w,
    int out_h,
    int use_hw,
    int enable_gpu_out,
    char *err_buf,
    int err_len
) {
    KinoDemuxer *d = kino_demuxer_open(path, start_secs, 1, 0, err_buf, err_len);
    if (!d) return NULL;
    KinoVideoCtx *v = kino_video_open_shared(d, start_secs, out_w, out_h, use_hw, enable_gpu_out, err_buf, err_len);
    kino_demuxer_release(d);
    return v;
}

KinoGpuPool *kino_video_get_gpu_pool(KinoVideoCtx *v) {
    if (!v || !v->gpu_pool || !v->gpu_out_enabled) return NULL;
    kino_gpu_pool_retain(v->gpu_pool);
    return v->gpu_pool;
}

const char *kino_video_hw_backend(KinoVideoCtx *v) {
    return (v && v->hw_active) ? v->hw_backend_name : NULL;
}

static int copy_or_convert_to_nv12(KinoVideoCtx *v, AVFrame *src, uint8_t *dst_nv12, int dst_len) {
    int y_size = v->out_w * v->out_h;
    int uv_h = v->out_h / 2;
    int uv_size = v->out_w * uv_h;
    if (dst_len < y_size + uv_size) return -1;

    uint8_t *dst_y = dst_nv12;
    uint8_t *dst_uv = dst_nv12 + y_size;

    if (src->format == AV_PIX_FMT_NV12 && src->width == v->out_w && src->height == v->out_h) {
        for (int row = 0; row < v->out_h; row++) {
            memcpy(dst_y + row * v->out_w, src->data[0] + row * src->linesize[0], (size_t)v->out_w);
        }
        for (int row = 0; row < uv_h; row++) {
            memcpy(dst_uv + row * v->out_w, src->data[1] + row * src->linesize[1], (size_t)v->out_w);
        }
        return 0;
    }

    if (src->format == AV_PIX_FMT_P010LE && src->width == v->out_w && src->height == v->out_h) {
        for (int row = 0; row < v->out_h; row++) {
            const uint8_t *src_row = src->data[0] + row * src->linesize[0];
            uint8_t *d = dst_y + row * v->out_w;
            for (int x = 0; x < v->out_w; x++) {
                d[x] = src_row[x * 2 + 1];
            }
        }
        for (int row = 0; row < uv_h; row++) {
            const uint8_t *src_uv = src->data[1] + row * src->linesize[1];
            uint8_t *d = dst_uv + row * v->out_w;
            for (int x = 0; x < v->out_w; x++) {
                d[x] = src_uv[x * 2 + 1];
            }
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

static int finish_cpu_frame(KinoVideoCtx *v, uint8_t *dst_nv12, int dst_len, double pts, double *out_pts) {
    AVFrame *src = v->frame;
    int is_hw_frame = (v->frame->hw_frames_ctx != NULL) ||
        (v->hw_pix_fmt != AV_PIX_FMT_NONE && v->frame->format == v->hw_pix_fmt);
    if (is_hw_frame) {
        if (!v->sw_frame) {
            v->sw_frame = av_frame_alloc();
            if (!v->sw_frame) {
                av_frame_unref(v->frame);
                return -1;
            }
        }
        av_frame_unref(v->sw_frame);
        v->sw_frame->format = AV_PIX_FMT_NV12;
        if (av_hwframe_transfer_data(v->sw_frame, v->frame, 0) < 0) {
            av_frame_unref(v->sw_frame);
            if (av_hwframe_transfer_data(v->sw_frame, v->frame, 0) < 0) {
                av_frame_unref(v->frame);
                return -1;
            }
        }
        src = v->sw_frame;
    }
    int conv = copy_or_convert_to_nv12(v, src, dst_nv12, dst_len);
    av_frame_unref(v->frame);
    if (src == v->sw_frame && v->sw_frame) av_frame_unref(v->sw_frame);
    if (conv < 0) return -1;
    if (out_pts) *out_pts = pts;
    return 1;
}

int kino_video_read_frame(
    KinoVideoCtx *v,
    int gpu_slot,
    uint8_t *dst_nv12,
    int dst_len,
    double min_pts,
    double *out_pts
) {
    if (!v) return -1;

    if (v->has_pending_sw) {
        if (!dst_nv12) return KINO_NEED_CPU_BUF;
        v->has_pending_sw = 0;
        return finish_cpu_frame(v, dst_nv12, dst_len, v->pending_sw_pts, out_pts);
    }

    for (;;) {
        int ret = avcodec_receive_frame(v->codec, v->frame);
        if (ret == 0) {
            int64_t ts = v->frame->best_effort_timestamp;
            double pts = (ts != AV_NOPTS_VALUE)
                ? (double)ts * v->time_base
                : (v->last_pts + v->fallback_frame_dur);
            v->last_pts = pts;

            double threshold = v->start_secs > min_pts ? v->start_secs : min_pts;
            if (threshold > 0.001 && pts + v->fallback_frame_dur * 0.5 < threshold) {
                av_frame_unref(v->frame);
                continue;
            }

#ifdef _WIN32
            if (gpu_slot >= 0 && v->gpu_out_enabled && v->gpu_pool) {
                if (v->frame->format == AV_PIX_FMT_D3D11 &&
                    kino_gpu_pool_store_win(v->gpu_pool, v->frame, gpu_slot) == 0) {
                    av_frame_unref(v->frame);
                    if (out_pts) *out_pts = pts;
                    return 2;
                }
                /* Fallback automatico a CPU NV12 senza perdere il frame corrente */
                v->gpu_out_enabled = 0;
                if (!dst_nv12) {
                    v->has_pending_sw = 1;
                    v->pending_sw_pts = pts;
                    return KINO_NEED_CPU_BUF;
                }
            }
#elif defined(__APPLE__)
            if (gpu_slot >= 0 && v->gpu_out_enabled && v->gpu_pool) {
                if (v->frame->format == AV_PIX_FMT_VIDEOTOOLBOX &&
                    kino_gpu_pool_store_macos(v->gpu_pool, v->frame, gpu_slot) == 0) {
                    if (out_pts) *out_pts = pts;
                    return 2;
                }
                /* Fallback automatico a CPU NV12 senza perdere il frame corrente */
                v->gpu_out_enabled = 0;
                if (!dst_nv12) {
                    v->has_pending_sw = 1;
                    v->pending_sw_pts = pts;
                    return KINO_NEED_CPU_BUF;
                }
            }
#else
            if (gpu_slot >= 0 && v->gpu_out_enabled && v->gpu_pool) {
                if ((v->frame->format == AV_PIX_FMT_VAAPI ||
                     v->frame->format == AV_PIX_FMT_DRM_PRIME) &&
                    kino_gpu_pool_store_linux(v->gpu_pool, v->frame, gpu_slot) == 0) {
                    if (out_pts) *out_pts = pts;
                    return 2;
                }
                /* Fallback automatico a CPU NV12 senza perdere il frame corrente */
                v->gpu_out_enabled = 0;
                if (!dst_nv12) {
                    v->has_pending_sw = 1;
                    v->pending_sw_pts = pts;
                    return KINO_NEED_CPU_BUF;
                }
            }
#endif

            if (!dst_nv12) {
                v->has_pending_sw = 1;
                v->pending_sw_pts = pts;
                return KINO_NEED_CPU_BUF;
            }
            return finish_cpu_frame(v, dst_nv12, dst_len, pts, out_pts);
        } else if (ret == AVERROR_EOF) {
            return 0;
        } else if (ret != AVERROR(EAGAIN)) {
            return ret;
        }

        if (v->eof_sent) return 0;

        for (;;) {
            int got = kino_demuxer_read_packet(v->demux, 1, v->pkt);
            if (!got) {
                avcodec_send_packet(v->codec, NULL);
                v->eof_sent = 1;
                break;
            }
            int s = avcodec_send_packet(v->codec, v->pkt);
            av_packet_unref(v->pkt);
            if (s < 0 && s != AVERROR(EAGAIN)) {
                continue;
            }
            break;
        }
    }
}

void kino_video_close(KinoVideoCtx *v) {
    if (!v) return;
    if (v->demux) {
        kino_demuxer_detach(v->demux, 1);
        kino_demuxer_release(v->demux);
    }
    if (v->sws) sws_freeContext(v->sws);
    if (v->pkt) av_packet_free(&v->pkt);
    if (v->frame) av_frame_free(&v->frame);
    if (v->sw_frame) av_frame_free(&v->sw_frame);
    if (v->codec) avcodec_free_context(&v->codec);
    if (v->gpu_pool) kino_gpu_pool_release(v->gpu_pool);
    if (v->hw_device_ctx) av_buffer_unref(&v->hw_device_ctx);
    free(v);
}

/* ==================== THUMBNAILS (anteprime timeline) ==================== */

/* Contesto indipendente dalla riproduzione: apre il file una seconda volta e decodifica
 * in software solo i keyframe, così la ricerca delle anteprime non disturba il player. */
typedef struct {
    AVFormatContext *fmt;
    AVCodecContext *codec;
    AVPacket *pkt;
    AVFrame *frame;
    struct SwsContext *sws;
    int stream_idx;
    double time_base;
    int out_w;
    int out_h;
} KinoThumbCtx;

void kino_thumb_close(KinoThumbCtx *t) {
    if (!t) return;
    if (t->sws) sws_freeContext(t->sws);
    if (t->pkt) av_packet_free(&t->pkt);
    if (t->frame) av_frame_free(&t->frame);
    if (t->codec) avcodec_free_context(&t->codec);
    if (t->fmt) avformat_close_input(&t->fmt);
    free(t);
}

KinoThumbCtx *kino_thumb_open(const char *path, int max_w, int max_h, char *err_buf, int err_len) {
    init_av_once();
    if (!path || max_w < 16 || max_h < 16) return NULL;
    KinoThumbCtx *t = (KinoThumbCtx *)calloc(1, sizeof(KinoThumbCtx));
    if (!t) return NULL;
    t->stream_idx = -1;

    int ret = avformat_open_input(&t->fmt, path, NULL, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open media", ret);
        free(t);
        return NULL;
    }
    t->fmt->probesize = 2 * 1024 * 1024;
    t->fmt->max_analyze_duration = 2 * AV_TIME_BASE;
    ret = avformat_find_stream_info(t->fmt, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to inspect media", ret);
        kino_thumb_close(t);
        return NULL;
    }

    for (unsigned i = 0; i < t->fmt->nb_streams; i++) {
        AVStream *st = t->fmt->streams[i];
        if (t->stream_idx < 0 && st->codecpar &&
            st->codecpar->codec_type == AVMEDIA_TYPE_VIDEO &&
            !(st->disposition & AV_DISPOSITION_ATTACHED_PIC) &&
            st->codecpar->width > 0 && st->codecpar->height > 0) {
            t->stream_idx = (int)i;
        } else {
            st->discard = AVDISCARD_ALL;
        }
    }
    if (t->stream_idx < 0) {
        copy_str(err_buf, (size_t)err_len, "No video stream found");
        kino_thumb_close(t);
        return NULL;
    }

    AVStream *st = t->fmt->streams[t->stream_idx];
    const AVCodec *dec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!dec) {
        copy_str(err_buf, (size_t)err_len, "Unsupported video codec");
        kino_thumb_close(t);
        return NULL;
    }
    t->codec = avcodec_alloc_context3(dec);
    if (!t->codec || avcodec_parameters_to_context(t->codec, st->codecpar) < 0) {
        copy_str(err_buf, (size_t)err_len, "Failed to configure thumbnail decoder");
        kino_thumb_close(t);
        return NULL;
    }
    t->codec->thread_count = 2;
    t->codec->thread_type = FF_THREAD_SLICE;
    t->codec->skip_frame = AVDISCARD_NONKEY;
    ret = avcodec_open2(t->codec, dec, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open thumbnail decoder", ret);
        kino_thumb_close(t);
        return NULL;
    }

    t->pkt = av_packet_alloc();
    t->frame = av_frame_alloc();
    if (!t->pkt || !t->frame) {
        copy_str(err_buf, (size_t)err_len, "Out of memory allocating thumbnail buffers");
        kino_thumb_close(t);
        return NULL;
    }
    t->time_base = av_q2d(st->time_base);

    double dar = stream_display_aspect(t->fmt, st);
    if (dar <= 0.0) dar = (double)st->codecpar->width / (double)st->codecpar->height;
    int w = max_w;
    int h = (int)((double)w / dar + 0.5);
    if (h > max_h) {
        h = max_h;
        w = (int)((double)h * dar + 0.5);
    }
    if (w < 16) w = 16;
    if (h < 16) h = 16;
    t->out_w = w & ~1;
    t->out_h = h & ~1;
    return t;
}

void kino_thumb_size(KinoThumbCtx *t, int *out_w, int *out_h) {
    if (out_w) *out_w = t ? t->out_w : 0;
    if (out_h) *out_h = t ? t->out_h : 0;
}

static int thumb_convert(KinoThumbCtx *t, uint8_t *dst_rgba, int dst_len) {
    int need = t->out_w * t->out_h * 4;
    if (dst_len < need || t->frame->width <= 0 || t->frame->height <= 0) return -1;
    t->sws = sws_getCachedContext(
        t->sws,
        t->frame->width,
        t->frame->height,
        (enum AVPixelFormat)t->frame->format,
        t->out_w,
        t->out_h,
        AV_PIX_FMT_RGBA,
        SWS_BILINEAR,
        NULL,
        NULL,
        NULL
    );
    if (!t->sws) return -1;
    uint8_t *dst_planes[4] = { dst_rgba, NULL, NULL, NULL };
    int dst_linesizes[4] = { t->out_w * 4, 0, 0, 0 };
    int h = sws_scale(
        t->sws,
        (const uint8_t *const *)t->frame->data,
        t->frame->linesize,
        0,
        t->frame->height,
        dst_planes,
        dst_linesizes
    );
    return h > 0 ? 0 : -1;
}

/* Decodifica il keyframe più vicino (precedente) a `secs` in RGBA `out_w * out_h`.
 * Ritorna 1 se il frame è stato scritto, 0 se non disponibile, < 0 su errore. */
int kino_thumb_grab(KinoThumbCtx *t, double secs, uint8_t *dst_rgba, int dst_len, double *out_pts) {
    if (!t || !dst_rgba || t->time_base <= 0.0) return -1;
    if (secs < 0.0) secs = 0.0;

    /* Stessa convenzione temporale del player: secondi = pts grezzo * time_base. */
    int64_t ts = (int64_t)(secs / t->time_base);
    if (av_seek_frame(t->fmt, t->stream_idx, ts, AVSEEK_FLAG_BACKWARD) < 0) {
        av_seek_frame(t->fmt, t->stream_idx, ts, AVSEEK_FLAG_BACKWARD | AVSEEK_FLAG_ANY);
    }
    avcodec_flush_buffers(t->codec);
    t->codec->skip_frame = AVDISCARD_NONKEY;

    int video_pkts = 0;
    int total_pkts = 0;
    int flushed = 0;
    for (;;) {
        int r = avcodec_receive_frame(t->codec, t->frame);
        if (r == 0) {
            int64_t bts = t->frame->best_effort_timestamp;
            if (out_pts) {
                *out_pts = (bts != AV_NOPTS_VALUE) ? (double)bts * t->time_base : secs;
            }
            int conv = thumb_convert(t, dst_rgba, dst_len);
            av_frame_unref(t->frame);
            return conv == 0 ? 1 : -1;
        }
        if (r == AVERROR_EOF) return 0;
        if (r != AVERROR(EAGAIN)) return r;
        if (flushed) return 0;

        /* Alcuni flussi non marcano i keyframe: dopo troppi pacchetti scartati decodifica tutto. */
        if (video_pkts == 96) t->codec->skip_frame = AVDISCARD_DEFAULT;
        if (video_pkts > 480 || total_pkts > 4096) return 0;

        int rd = av_read_frame(t->fmt, t->pkt);
        if (rd < 0) {
            avcodec_send_packet(t->codec, NULL);
            flushed = 1;
            continue;
        }
        total_pkts++;
        if (t->pkt->stream_index == t->stream_idx) {
            video_pkts++;
            avcodec_send_packet(t->codec, t->pkt);
        }
        av_packet_unref(t->pkt);
    }
}

/* ==================== AUDIO DECODER (libavcodec + libswresample) ==================== */

typedef struct {
    KinoDemuxer *demux;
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

KinoAudioCtx *kino_audio_open_shared(
    KinoDemuxer *demux,
    double start_secs,
    int out_sample_rate,
    int out_channels,
    char *err_buf,
    int err_len
) {
    if (!demux || demux->audio_stream_idx < 0) {
        copy_str(err_buf, (size_t)err_len, "No audio stream found");
        return NULL;
    }

    KinoAudioCtx *a = (KinoAudioCtx *)calloc(1, sizeof(KinoAudioCtx));
    if (!a) return NULL;
    a->stream_idx = demux->audio_stream_idx;
    a->out_sample_rate = out_sample_rate > 0 ? out_sample_rate : 48000;
    a->out_channels = out_channels > 0 ? out_channels : 2;
    a->start_secs = start_secs > 0.001 ? start_secs : 0.0;

    AVStream *st = demux->fmt->streams[a->stream_idx];
    const AVCodec *dec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!dec) {
        copy_str(err_buf, (size_t)err_len, "Unsupported audio codec");
        free(a);
        return NULL;
    }

    a->codec = avcodec_alloc_context3(dec);
    if (!a->codec || avcodec_parameters_to_context(a->codec, st->codecpar) < 0) {
        copy_str(err_buf, (size_t)err_len, "Failed to configure audio decoder");
        if (a->codec) avcodec_free_context(&a->codec);
        free(a);
        return NULL;
    }
    a->codec->thread_count = 1;

    int ret = avcodec_open2(a->codec, dec, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open audio decoder", ret);
        avcodec_free_context(&a->codec);
        free(a);
        return NULL;
    }

#if LIBAVUTIL_VERSION_INT >= AV_VERSION_INT(57, 24, 100) && LIBSWRESAMPLE_VERSION_INT >= AV_VERSION_INT(4, 5, 100)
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
#else
    int64_t out_layout = av_get_default_channel_layout(a->out_channels);
    int64_t in_layout = a->codec->channel_layout != 0
        ? (int64_t)a->codec->channel_layout
        : av_get_default_channel_layout(a->codec->channels > 0 ? a->codec->channels : 2);

    a->swr = swr_alloc_set_opts(
        NULL,
        out_layout,
        AV_SAMPLE_FMT_FLT,
        a->out_sample_rate,
        in_layout,
        a->codec->sample_fmt,
        a->codec->sample_rate > 0 ? a->codec->sample_rate : 48000,
        0,
        NULL
    );
    ret = a->swr ? 0 : AVERROR(ENOMEM);
#endif

    if (ret < 0 || !a->swr || swr_init(a->swr) < 0) {
        copy_str(err_buf, (size_t)err_len, "Failed to initialize audio resampler");
        if (a->swr) swr_free(&a->swr);
        avcodec_free_context(&a->codec);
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
        free(a);
        return NULL;
    }

    kino_demuxer_retain(demux);
    a->demux = demux;
    return a;
}

KinoAudioCtx *kino_audio_open(
    const char *path,
    double start_secs,
    int out_sample_rate,
    int out_channels,
    char *err_buf,
    int err_len
) {
    KinoDemuxer *d = kino_demuxer_open(path, start_secs, 0, 1, err_buf, err_len);
    if (!d) return NULL;
    KinoAudioCtx *a = kino_audio_open_shared(d, start_secs, out_sample_rate, out_channels, err_buf, err_len);
    kino_demuxer_release(d);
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
            int got = kino_demuxer_read_packet(a->demux, 0, a->pkt);
            if (!got) {
                avcodec_send_packet(a->codec, NULL);
                a->eof_sent = 1;
                break;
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
    if (a->demux) {
        kino_demuxer_detach(a->demux, 0);
        kino_demuxer_release(a->demux);
    }
    free(a->stash);
    if (a->pkt) av_packet_free(&a->pkt);
    if (a->frame) av_frame_free(&a->frame);
    if (a->swr) swr_free(&a->swr);
    if (a->codec) avcodec_free_context(&a->codec);
    free(a);
}

/* ==================== SUBTITLE EXTRACTION (in-process) ==================== */

typedef void (*KinoSubCallback)(double start_secs, double end_secs, const char *text, void *user_data);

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

static uint8_t ttx_bit_reverse(uint8_t b) {
    b = (uint8_t)(((b & 0xF0u) >> 4) | ((b & 0x0Fu) << 4));
    b = (uint8_t)(((b & 0xCCu) >> 2) | ((b & 0x33u) << 2));
    b = (uint8_t)(((b & 0xAAu) >> 1) | ((b & 0x55u) << 1));
    return b;
}

static int ttx_popcount8(uint8_t x) {
    int c = 0;
    while (x) {
        c += (x & 1u);
        x >>= 1;
    }
    return c;
}

static int ttx_hamming_8_4(uint8_t wire_byte) {
    /* ETS 300 706 Table 12 (LSB-first transmission order) */
    static const uint8_t K_HAMMING[16] = {
        0x15, 0x02, 0x49, 0x5E, 0x64, 0x73, 0x38, 0x2F,
        0xD0, 0xC7, 0x8C, 0x9B, 0xA1, 0xB6, 0xFD, 0xEA
    };
    for (int i = 0; i < 16; i++) {
        if (ttx_popcount8((uint8_t)(wire_byte ^ K_HAMMING[i])) <= 1) {
            return i;
        }
    }
    return -1;
}

#define KINO_TTX_ROWS 24
#define KINO_TTX_COLS 40

typedef struct {
    int active;
    int is_subtitle;
    int page_num;
    double start_pts;
    char rows[KINO_TTX_ROWS][KINO_TTX_COLS + 1];
    int row_has_text[KINO_TTX_ROWS];
} KinoTtxMag;

static void ttx_mag_reset(KinoTtxMag *m) {
    memset(m, 0, sizeof(*m));
}

static void ttx_mag_flush(
    KinoTtxMag *m,
    double end_pts,
    KinoSubCallback cb,
    void *user_data
) {
    if (!m->active || !m->is_subtitle) {
        m->active = 0;
        return;
    }
    char out[2048];
    size_t len = 0;
    for (int r = 1; r < KINO_TTX_ROWS; r++) {
        if (!m->row_has_text[r]) continue;
        const char *line = m->rows[r];
        size_t l = strlen(line);
        while (l > 0 && line[l - 1] == ' ') l--;
        size_t s = 0;
        while (s < l && line[s] == ' ') s++;
        if (s >= l) continue;
        if (len > 0 && len + 1 < sizeof(out)) {
            out[len++] = '\n';
        }
        size_t take = l - s;
        if (len + take >= sizeof(out)) take = sizeof(out) - 1 - len;
        if (take > 0) {
            memcpy(out + len, line + s, take);
            len += take;
        }
    }
    out[len] = '\0';
    if (len > 0) {
        double start = m->start_pts < 0.0 ? 0.0 : m->start_pts;
        double end = end_pts > start + 0.05 ? end_pts : start + 3.0;
        cb(start, end, out, user_data);
    }
    m->active = 0;
}

static void ttx_decode_row(const uint8_t *payload, char out_row[KINO_TTX_COLS + 1]) {
    int last_space = 1;
    int pos = 0;
    for (int i = 0; i < KINO_TTX_COLS; i++) {
        uint8_t ch = (uint8_t)(ttx_bit_reverse(payload[i]) & 0x7Fu);
        if (ch < 0x20u || ch == 0x7Fu) {
            if (!last_space && pos < KINO_TTX_COLS) {
                out_row[pos++] = ' ';
                last_space = 1;
            }
        } else {
            if (pos < KINO_TTX_COLS) {
                out_row[pos++] = (char)ch;
                last_space = (ch == ' ');
            }
        }
    }
    while (pos > 0 && out_row[pos - 1] == ' ') pos--;
    out_row[pos] = '\0';
}

static int kino_extract_teletext_fallback(
    AVFormatContext *fmt,
    AVStream *st,
    int stream_idx,
    KinoSubCallback cb,
    void *user_data
) {
    AVPacket *pkt = av_packet_alloc();
    if (!pkt) return -1;

    KinoTtxMag mags[8];
    for (int i = 0; i < 8; i++) ttx_mag_reset(&mags[i]);

    double time_base = av_q2d(st->time_base);
    double last_pts = 0.0;

    while (av_read_frame(fmt, pkt) >= 0) {
        if (pkt->stream_index != stream_idx || !pkt->data || pkt->size < 1) {
            av_packet_unref(pkt);
            continue;
        }
        double pts = (pkt->pts != AV_NOPTS_VALUE)
            ? (double)pkt->pts * time_base
            : ((pkt->dts != AV_NOPTS_VALUE) ? (double)pkt->dts * time_base : last_pts);
        if (pts < 0.0) pts = 0.0;
        last_pts = pts;

        const uint8_t *buf = pkt->data;
        int sz = pkt->size;
        uint8_t data_id = buf[0];
        if (data_id < 0x10u || data_id > 0x1Fu) {
            av_packet_unref(pkt);
            continue;
        }

        int off = 1;
        while (off + 2 <= sz) {
            uint8_t unit_id = buf[off];
            uint8_t unit_len = buf[off + 1];
            off += 2;
            if (off + unit_len > sz) break;
            if ((unit_id == 0x02u || unit_id == 0x03u) && unit_len == 0x2Cu) {
                const uint8_t *unit = buf + off;
                uint8_t framing = unit[1];
                if (framing == 0xE4u) {
                    int mrag0 = ttx_hamming_8_4(unit[2]);
                    int mrag1 = ttx_hamming_8_4(unit[3]);
                    if (mrag0 >= 0 && mrag1 >= 0) {
                        int mag = mrag0 & 0x07;
                        int pkt_num = ((mrag0 >> 3) & 0x01) | (mrag1 << 1);
                        KinoTtxMag *m = &mags[mag];

                        if (pkt_num == 0) {
                            int pu = ttx_hamming_8_4(unit[4]);
                            int pt = ttx_hamming_8_4(unit[5]);
                            int c_sub = ttx_hamming_8_4(unit[7]);
                            int c_mid = ttx_hamming_8_4(unit[9]);
                            if (pu >= 0 && pt >= 0) {
                                ttx_mag_flush(m, pts, cb, user_data);
                                int page_units = pu;
                                int page_tens = pt;
                                int page_num = page_tens * 16 + page_units;
                                int erase = (c_sub >= 0) ? ((c_sub >> 3) & 1) : 0;
                                int is_sub = (c_mid >= 0) ? ((c_mid >> 1) & 1) : 0;
                                if (unit_id == 0x03u) is_sub = 1;
                                (void)erase;
                                if (page_num != 0xFF) {
                                    ttx_mag_reset(m);
                                    m->active = 1;
                                    m->is_subtitle = is_sub;
                                    m->page_num = page_num;
                                    m->start_pts = pts;
                                }
                            }
                        } else if (pkt_num >= 1 && pkt_num < KINO_TTX_ROWS && m->active && m->is_subtitle) {
                            ttx_decode_row(unit + 4, m->rows[pkt_num]);
                            m->row_has_text[pkt_num] = (m->rows[pkt_num][0] != '\0');
                        }
                    }
                }
            }
            off += unit_len;
        }
        av_packet_unref(pkt);
    }

    for (int i = 0; i < 8; i++) {
        ttx_mag_flush(&mags[i], last_pts + 3.0, cb, user_data);
    }

    av_packet_free(&pkt);
    return 0;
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
    int is_teletext = (st->codecpar->codec_id == AV_CODEC_ID_DVB_TELETEXT);
    const AVCodec *dec = avcodec_find_decoder(st->codecpar->codec_id);
    if (!dec) {
        if (is_teletext) {
            int rc = kino_extract_teletext_fallback(fmt, st, stream_idx, cb, user_data);
            avformat_close_input(&fmt);
            return rc;
        }
        copy_str(err_buf, (size_t)err_len, "Unsupported subtitle codec");
        avformat_close_input(&fmt);
        return -1;
    }

    AVDictionary *opts = NULL;
    if (is_teletext) {
        av_dict_set(&opts, "txt_format", "text", 0);
        av_dict_set(&opts, "txt_page", "subtitle", 0);
    }

    AVCodecContext *codec = avcodec_alloc_context3(dec);
    int opened = (codec && avcodec_parameters_to_context(codec, st->codecpar) >= 0 &&
                  avcodec_open2(codec, dec, opts ? &opts : NULL) >= 0);
    av_dict_free(&opts);
    if (!opened) {
        if (codec) avcodec_free_context(&codec);
        if (is_teletext) {
            int rc = kino_extract_teletext_fallback(fmt, st, stream_idx, cb, user_data);
            avformat_close_input(&fmt);
            return rc;
        }
        copy_str(err_buf, (size_t)err_len, "Failed to open subtitle decoder");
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

typedef void (*KinoBitmapSubCallback)(
    double start_secs,
    double end_secs,
    int canvas_w,
    int canvas_h,
    int x,
    int y,
    int w,
    int h,
    const uint8_t *indices,
    int stride,
    const uint32_t *palette,
    int is_new_packet,
    void *user_data
);

int kino_extract_bitmap_subtitles(
    const char *path,
    int subtitle_index,
    KinoBitmapSubCallback cb,
    void *user_data,
    char *err_buf,
    int err_len
) {
    init_av_once();
    if (!path || !cb || subtitle_index < 0) return -1;

    AVFormatContext *fmt = NULL;
    int ret = avformat_open_input(&fmt, path, NULL, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to open media for bitmap subtitles", ret);
        return ret;
    }

    fmt->probesize = 2 * 1024 * 1024;
    fmt->max_analyze_duration = 2 * AV_TIME_BASE;
    ret = avformat_find_stream_info(fmt, NULL);
    if (ret < 0) {
        write_av_err(err_buf, err_len, "Failed to inspect bitmap subtitles", ret);
        avformat_close_input(&fmt);
        return ret;
    }

    int stream_idx = -1;
    int sub_counter = 0;
    int fallback_video_w = 0;
    int fallback_video_h = 0;
    for (unsigned i = 0; i < fmt->nb_streams; i++) {
        AVStream *st = fmt->streams[i];
        if (!st->codecpar) continue;
        if (st->codecpar->codec_type == AVMEDIA_TYPE_VIDEO &&
            !(st->disposition & AV_DISPOSITION_ATTACHED_PIC) &&
            fallback_video_w == 0 && st->codecpar->width > 0 && st->codecpar->height > 0) {
            fallback_video_w = st->codecpar->width;
            fallback_video_h = st->codecpar->height;
        }
        if (st->codecpar->codec_type == AVMEDIA_TYPE_SUBTITLE) {
            if (sub_counter == subtitle_index) {
                stream_idx = (int)i;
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
        copy_str(err_buf, (size_t)err_len, "Unsupported bitmap subtitle codec");
        avformat_close_input(&fmt);
        return -1;
    }

    AVCodecContext *codec = avcodec_alloc_context3(dec);
    if (!codec || avcodec_parameters_to_context(codec, st->codecpar) < 0 ||
        avcodec_open2(codec, dec, NULL) < 0) {
        copy_str(err_buf, (size_t)err_len, "Failed to open bitmap subtitle decoder");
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
            double base_pts;
            if (sub.pts != AV_NOPTS_VALUE) {
                base_pts = (double)sub.pts / (double)AV_TIME_BASE;
            } else if (pkt->pts != AV_NOPTS_VALUE) {
                base_pts = (double)pkt->pts * time_base;
            } else if (pkt->dts != AV_NOPTS_VALUE) {
                base_pts = (double)pkt->dts * time_base;
            } else {
                base_pts = 0.0;
            }
            double start = base_pts + (double)sub.start_display_time / 1000.0;
            if (start < 0.0) start = 0.0;

            double end;
            if (sub.end_display_time > sub.start_display_time && sub.end_display_time < 36000000u) {
                end = base_pts + (double)sub.end_display_time / 1000.0;
            } else if (pkt->duration > 0) {
                end = base_pts + (double)pkt->duration * time_base;
            } else {
                end = -1.0;
            }

            int canvas_w = codec->width > 0 ? codec->width
                : (st->codecpar->width > 0 ? st->codecpar->width : fallback_video_w);
            int canvas_h = codec->height > 0 ? codec->height
                : (st->codecpar->height > 0 ? st->codecpar->height : fallback_video_h);

            if (sub.num_rects == 0) {
                cb(start, start, canvas_w, canvas_h, 0, 0, 0, 0, NULL, 0, NULL, 1, user_data);
            } else {
                int first = 1;
                for (unsigned r = 0; r < sub.num_rects; r++) {
                    AVSubtitleRect *rect = sub.rects[r];
                    if (!rect) continue;
                    if (rect->type == SUBTITLE_BITMAP && rect->w > 0 && rect->h > 0 &&
                        rect->data[0] && rect->data[1]) {
                        cb(
                            start,
                            end,
                            canvas_w,
                            canvas_h,
                            rect->x,
                            rect->y,
                            rect->w,
                            rect->h,
                            rect->data[0],
                            rect->linesize[0],
                            (const uint32_t *)rect->data[1],
                            first,
                            user_data
                        );
                        first = 0;
                    }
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
