#ifdef _WIN32
#define COBJMACROS
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <d3d11.h>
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

static const GUID KINO_IID_ID3D11VideoDevice = {
    0x10EC4D5B, 0x975A, 0x4689, { 0xB9, 0xE4, 0xD0, 0xAA, 0xC3, 0x0F, 0xE3, 0x33 }
};
static const GUID KINO_IID_ID3D11VideoContext = {
    0x61F21C45, 0x3C0E, 0x4a74, { 0x9C, 0xEA, 0x67, 0x10, 0x0D, 0x9A, 0xD5, 0xE4 }
};
static const GUID KINO_IID_ID3D10Multithread = {
    0x9B7E4E00, 0x342C, 0x4106, { 0xA1, 0x9F, 0x4F, 0x27, 0x04, 0xF6, 0x89, 0xF0 }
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
typedef struct {
    AVBufferRef *hw_device_ctx;
    ID3D11Device *device;
    ID3D11DeviceContext *ctx;
    ID3D11VideoDevice *video_dev;
    ID3D11VideoContext *video_ctx;
    ID3D11VideoProcessorEnumerator *vp_enum;
    ID3D11VideoProcessor *vp;
    ID3D11Texture2D *rgba_tex[KINO_GPU_SLOTS];
    ID3D11VideoProcessorOutputView *out_view[KINO_GPU_SLOTS];
    int src_w;
    int src_h;
    int out_w;
    int out_h;
    int refcount;
    KinoMutex lock;
} KinoGpuPool;

static void kino_gpu_pool_release_views(KinoGpuPool *p) {
    for (int i = 0; i < KINO_GPU_SLOTS; i++) {
        if (p->out_view[i]) {
            ID3D11VideoProcessorOutputView_Release(p->out_view[i]);
            p->out_view[i] = NULL;
        }
        if (p->rgba_tex[i]) {
            ID3D11Texture2D_Release(p->rgba_tex[i]);
            p->rgba_tex[i] = NULL;
        }
    }
    if (p->vp) {
        ID3D11VideoProcessor_Release(p->vp);
        p->vp = NULL;
    }
    if (p->vp_enum) {
        ID3D11VideoProcessorEnumerator_Release(p->vp_enum);
        p->vp_enum = NULL;
    }
}

static KinoGpuPool *kino_gpu_pool_create(AVBufferRef *hw_device_ctx, int out_w, int out_h) {
    if (!hw_device_ctx || out_w < 2 || out_h < 2) return NULL;
    AVHWDeviceContext *dev_ctx = (AVHWDeviceContext *)hw_device_ctx->data;
    AVD3D11VADeviceContext *d3d_ctx = (AVD3D11VADeviceContext *)dev_ctx->hwctx;
    if (!d3d_ctx || !d3d_ctx->device || !d3d_ctx->device_context) return NULL;

    KinoGpuPool *p = (KinoGpuPool *)calloc(1, sizeof(KinoGpuPool));
    if (!p) return NULL;
    p->hw_device_ctx = av_buffer_ref(hw_device_ctx);
    p->device = d3d_ctx->device;
    p->ctx = d3d_ctx->device_context;
    p->out_w = out_w;
    p->out_h = out_h;
    p->refcount = 1;
    kino_mutex_init(&p->lock);

    KinoID3D10Multithread *mt = NULL;
    if (SUCCEEDED(ID3D11Device_QueryInterface(p->device, &KINO_IID_ID3D10Multithread, (void **)&mt)) && mt) {
        mt->lpVtbl->SetMultithreadProtected(mt, TRUE);
        mt->lpVtbl->Release(mt);
    }

    HRESULT hr = ID3D11Device_QueryInterface(p->device, &KINO_IID_ID3D11VideoDevice, (void **)&p->video_dev);
    if (FAILED(hr) || !p->video_dev) goto fail;

    hr = ID3D11DeviceContext_QueryInterface(p->ctx, &KINO_IID_ID3D11VideoContext, (void **)&p->video_ctx);
    if (FAILED(hr) || !p->video_ctx) goto fail;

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

    for (int i = 0; i < KINO_GPU_SLOTS; i++) {
        hr = ID3D11Device_CreateTexture2D(p->device, &td, NULL, &p->rgba_tex[i]);
        if (FAILED(hr) || !p->rgba_tex[i]) goto fail;
    }
    return p;

fail:
    kino_gpu_pool_release_views(p);
    if (p->video_ctx) ID3D11VideoContext_Release(p->video_ctx);
    if (p->video_dev) ID3D11VideoDevice_Release(p->video_dev);
    if (p->hw_device_ctx) av_buffer_unref(&p->hw_device_ctx);
    kino_mutex_destroy(&p->lock);
    free(p);
    return NULL;
}

static int kino_gpu_pool_ensure_vp(KinoGpuPool *p, int src_w, int src_h) {
    if (p->vp && p->src_w == src_w && p->src_h == src_h) return 0;

    for (int i = 0; i < KINO_GPU_SLOTS; i++) {
        if (p->out_view[i]) {
            ID3D11VideoProcessorOutputView_Release(p->out_view[i]);
            p->out_view[i] = NULL;
        }
    }
    if (p->vp) {
        ID3D11VideoProcessor_Release(p->vp);
        p->vp = NULL;
    }
    if (p->vp_enum) {
        ID3D11VideoProcessorEnumerator_Release(p->vp_enum);
        p->vp_enum = NULL;
    }

    D3D11_VIDEO_PROCESSOR_CONTENT_DESC desc;
    memset(&desc, 0, sizeof(desc));
    desc.InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
    desc.InputWidth = (UINT)src_w;
    desc.InputHeight = (UINT)src_h;
    desc.OutputWidth = (UINT)p->out_w;
    desc.OutputHeight = (UINT)p->out_h;
    desc.Usage = D3D11_VIDEO_USAGE_PLAYBACK_NORMAL;

    HRESULT hr = ID3D11VideoDevice_CreateVideoProcessorEnumerator(p->video_dev, &desc, &p->vp_enum);
    if (FAILED(hr) || !p->vp_enum) return -1;

    hr = ID3D11VideoDevice_CreateVideoProcessor(p->video_dev, p->vp_enum, 0, &p->vp);
    if (FAILED(hr) || !p->vp) return -1;

    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC ovd;
    memset(&ovd, 0, sizeof(ovd));
    ovd.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
    ovd.Texture2D.MipSlice = 0;

    for (int i = 0; i < KINO_GPU_SLOTS; i++) {
        hr = ID3D11VideoDevice_CreateVideoProcessorOutputView(
            p->video_dev,
            (ID3D11Resource *)p->rgba_tex[i],
            p->vp_enum,
            &ovd,
            &p->out_view[i]
        );
        if (FAILED(hr) || !p->out_view[i]) return -1;
    }

    p->src_w = src_w;
    p->src_h = src_h;
    return 0;
}

static int kino_gpu_pool_blit(KinoGpuPool *p, AVFrame *frame, int slot) {
    if (!p || !frame || slot < 0 || slot >= KINO_GPU_SLOTS) return -1;
    ID3D11Texture2D *src_tex = (ID3D11Texture2D *)frame->data[0];
    UINT src_slice = (UINT)(intptr_t)frame->data[1];
    if (!src_tex) return -1;

    AVHWDeviceContext *dev_ctx = (AVHWDeviceContext *)p->hw_device_ctx->data;
    AVD3D11VADeviceContext *d3d_ctx = (AVD3D11VADeviceContext *)dev_ctx->hwctx;

    if (d3d_ctx->lock) d3d_ctx->lock(d3d_ctx->lock_ctx);

    int rc = -1;
    if (kino_gpu_pool_ensure_vp(p, frame->width, frame->height) == 0) {
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC ivd;
        memset(&ivd, 0, sizeof(ivd));
        ivd.FourCC = 0;
        ivd.ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D;
        ivd.Texture2D.MipSlice = 0;
        ivd.Texture2D.ArraySlice = src_slice;

        ID3D11VideoProcessorInputView *in_view = NULL;
        HRESULT hr = ID3D11VideoDevice_CreateVideoProcessorInputView(
            p->video_dev,
            (ID3D11Resource *)src_tex,
            p->vp_enum,
            &ivd,
            &in_view
        );
        if (SUCCEEDED(hr) && in_view) {
            RECT src_rect = { 0, 0, frame->width, frame->height };
            RECT dst_rect = { 0, 0, p->out_w, p->out_h };
            ID3D11VideoContext_VideoProcessorSetStreamFrameFormat(
                p->video_ctx, p->vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE
            );
            ID3D11VideoContext_VideoProcessorSetStreamSourceRect(p->video_ctx, p->vp, 0, TRUE, &src_rect);
            ID3D11VideoContext_VideoProcessorSetStreamDestRect(p->video_ctx, p->vp, 0, TRUE, &dst_rect);
            ID3D11VideoContext_VideoProcessorSetOutputTargetRect(p->video_ctx, p->vp, TRUE, &dst_rect);

            D3D11_VIDEO_PROCESSOR_STREAM stream;
            memset(&stream, 0, sizeof(stream));
            stream.Enable = TRUE;
            stream.pInputSurface = in_view;

            hr = ID3D11VideoContext_VideoProcessorBlt(
                p->video_ctx, p->vp, p->out_view[slot], 0, 1, &stream
            );
            ID3D11VideoProcessorInputView_Release(in_view);
            if (SUCCEEDED(hr)) {
                ID3D11DeviceContext_Flush(p->ctx);
                rc = 0;
            }
        }
    }

    if (d3d_ctx->unlock) d3d_ctx->unlock(d3d_ctx->lock_ctx);
    return rc;
}

void kino_gpu_pool_retain(KinoGpuPool *p) {
    if (!p) return;
    kino_mutex_lock(&p->lock);
    p->refcount++;
    kino_mutex_unlock(&p->lock);
}

void kino_gpu_pool_lock(KinoGpuPool *p) {
    if (!p || !p->hw_device_ctx) return;
    AVHWDeviceContext *dev_ctx = (AVHWDeviceContext *)p->hw_device_ctx->data;
    AVD3D11VADeviceContext *d3d_ctx = (AVD3D11VADeviceContext *)dev_ctx->hwctx;
    if (d3d_ctx && d3d_ctx->lock) {
        d3d_ctx->lock(d3d_ctx->lock_ctx);
    }
}

void kino_gpu_pool_unlock(KinoGpuPool *p) {
    if (!p || !p->hw_device_ctx) return;
    AVHWDeviceContext *dev_ctx = (AVHWDeviceContext *)p->hw_device_ctx->data;
    AVD3D11VADeviceContext *d3d_ctx = (AVD3D11VADeviceContext *)dev_ctx->hwctx;
    if (d3d_ctx && d3d_ctx->unlock) {
        d3d_ctx->unlock(d3d_ctx->lock_ctx);
    }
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
    kino_gpu_pool_release_views(p);
    if (p->video_ctx) ID3D11VideoContext_Release(p->video_ctx);
    if (p->video_dev) ID3D11VideoDevice_Release(p->video_dev);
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

void *kino_gpu_pool_device(KinoGpuPool *p) {
    return p ? (void *)p->device : NULL;
}

void *kino_gpu_pool_texture(KinoGpuPool *p, int slot) {
    if (!p || slot < 0 || slot >= KINO_GPU_SLOTS) return NULL;
    return (void *)p->rgba_tex[slot];
}

int kino_gpu_pool_get_macos_surface(KinoGpuPool *p, int slot, KinoMacSurfaceDesc *out) {
    (void)p; (void)slot; (void)out;
    return -1;
}

int kino_gpu_pool_get_linux_dmabuf(KinoGpuPool *p, int slot, KinoLinuxDmabufDesc *out) {
    (void)p; (void)slot; (void)out;
    return -1;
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
                    kino_gpu_pool_blit(v->gpu_pool, v->frame, gpu_slot) == 0) {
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
