// Chippy's own small FFmpeg decoder, for files FFmpeg can play that
// vgmstream won't open (vgmstream hands FFmpeg no file of 4 KB or less, and
// short AMR voice memos are smaller). Decodes a file held in memory to
// interleaved stereo float at the file's own rate.
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/channel_layout.h>
#include <libavutil/opt.h>
#include <libswresample/swresample.h>

typedef struct chippy_ff {
	const uint8_t *data;
	size_t len, pos;
	AVIOContext *io;
	AVFormatContext *fmt;
	AVCodecContext *dec;
	SwrContext *swr;
	AVPacket *pkt;
	AVFrame *frame;
	int stream;
	int rate;
	int eof;
	// Converted samples not handed out yet (stereo frames).
	float *pending;
	int pending_frames, pending_pos, pending_cap;
} chippy_ff;

static int io_read(void *opaque, uint8_t *buf, int size) {
	chippy_ff *f = opaque;
	size_t left = f->len - f->pos;
	if (left == 0)
		return AVERROR_EOF;
	if ((size_t)size > left)
		size = (int)left;
	memcpy(buf, f->data + f->pos, size);
	f->pos += size;
	return size;
}

static int64_t io_seek(void *opaque, int64_t off, int whence) {
	chippy_ff *f = opaque;
	if (whence & AVSEEK_SIZE)
		return (int64_t)f->len;
	whence &= ~AVSEEK_FORCE;
	int64_t to = whence == SEEK_SET ? off : whence == SEEK_CUR ? (int64_t)f->pos + off : (int64_t)f->len + off;
	if (to < 0 || to > (int64_t)f->len)
		return -1;
	f->pos = (size_t)to;
	return to;
}

void chippy_ff_close(chippy_ff *f) {
	if (!f)
		return;
	av_frame_free(&f->frame);
	av_packet_free(&f->pkt);
	swr_free(&f->swr);
	avcodec_free_context(&f->dec);
	avformat_close_input(&f->fmt);
	if (f->io) {
		av_freep(&f->io->buffer);
		avio_context_free(&f->io);
	}
	free(f->pending);
	free(f);
}

// avformat_open_input, for this file and vgmstream (built with it renamed
// to this), without FFmpeg's libgme demuxer: Chippy plays those formats
// with its own patched, static libgme, whose symbols the system libgme's
// calls reach instead of its own, and crash in (found by fuzzing).
int chippy_avformat_open_input(AVFormatContext **ps, const char *url, const AVInputFormat *fmt,
                               AVDictionary **options) {
	if (!fmt && *ps && (*ps)->pb) {
		if (av_probe_input_buffer2((*ps)->pb, &fmt, url ? url : "", NULL, 0, 0) < 0 || !fmt ||
		    !strcmp(fmt->name, "libgme")) {
			avformat_free_context(*ps);
			*ps = NULL;
			return AVERROR_INVALIDDATA;
		}
	}
	return avformat_open_input(ps, url, fmt, options);
}

// Opens `len` bytes at `data`, which must stay valid until closed.
chippy_ff *chippy_ff_open(const uint8_t *data, size_t len) {
	av_log_set_level(AV_LOG_QUIET);
	chippy_ff *f = calloc(1, sizeof *f);
	if (!f)
		return NULL;
	f->data = data;
	f->len = len;
	unsigned char *buf = av_malloc(4096);
	f->io = avio_alloc_context(buf, 4096, 0, f, io_read, NULL, io_seek);
	f->fmt = avformat_alloc_context();
	if (!f->io || !f->fmt)
		goto fail;
	f->fmt->pb = f->io;
	if (chippy_avformat_open_input(&f->fmt, NULL, NULL, NULL) < 0) {
		f->fmt = NULL; // freed by avformat_open_input
		goto fail;
	}
	if (avformat_find_stream_info(f->fmt, NULL) < 0)
		goto fail;
	const AVCodec *codec = NULL;
	f->stream = av_find_best_stream(f->fmt, AVMEDIA_TYPE_AUDIO, -1, -1, &codec, 0);
	if (f->stream < 0 || !codec)
		goto fail;
	f->dec = avcodec_alloc_context3(codec);
	if (!f->dec || avcodec_parameters_to_context(f->dec, f->fmt->streams[f->stream]->codecpar) < 0 ||
	    avcodec_open2(f->dec, codec, NULL) < 0)
		goto fail;
	f->rate = f->dec->sample_rate;
	if (f->rate <= 0)
		goto fail;
	AVChannelLayout stereo = AV_CHANNEL_LAYOUT_STEREO;
	if (f->dec->ch_layout.order == AV_CHANNEL_ORDER_UNSPEC)
		av_channel_layout_default(&f->dec->ch_layout, f->dec->ch_layout.nb_channels);
	if (swr_alloc_set_opts2(&f->swr, &stereo, AV_SAMPLE_FMT_FLT, f->rate, &f->dec->ch_layout,
	                        f->dec->sample_fmt, f->rate, 0, NULL) < 0 ||
	    swr_init(f->swr) < 0)
		goto fail;
	f->pkt = av_packet_alloc();
	f->frame = av_frame_alloc();
	if (!f->pkt || !f->frame)
		goto fail;
	return f;
fail:
	chippy_ff_close(f);
	return NULL;
}

int chippy_ff_rate(chippy_ff *f) { return f->rate; }

// The length in milliseconds, or -1 if not known.
int64_t chippy_ff_duration_ms(chippy_ff *f) {
	AVStream *s = f->fmt->streams[f->stream];
	if (s->duration > 0)
		return av_rescale_q(s->duration, s->time_base, (AVRational){1, 1000});
	if (f->fmt->duration > 0)
		return f->fmt->duration / 1000;
	return -1;
}

// The codec's name ("amrnb").
const char *chippy_ff_codec(chippy_ff *f) { return f->dec->codec->name; }

// A tag of the file ("title", "artist"...), or NULL.
const char *chippy_ff_tag(chippy_ff *f, const char *key) {
	AVDictionaryEntry *e = av_dict_get(f->fmt->metadata, key, NULL, 0);
	if (!e)
		e = av_dict_get(f->fmt->streams[f->stream]->metadata, key, NULL, 0);
	return e ? e->value : NULL;
}

// Decodes one more frame into `pending`; returns 0 at the end.
static int refill(chippy_ff *f) {
	for (;;) {
		int r = avcodec_receive_frame(f->dec, f->frame);
		if (r == 0) {
			int out = swr_get_out_samples(f->swr, f->frame->nb_samples);
			if (out > f->pending_cap) {
				float *p = realloc(f->pending, (size_t)out * 2 * sizeof(float));
				if (!p)
					return 0;
				f->pending = p;
				f->pending_cap = out;
			}
			uint8_t *dst = (uint8_t *)f->pending;
			int n = swr_convert(f->swr, &dst, out, (const uint8_t **)f->frame->extended_data,
			                    f->frame->nb_samples);
			av_frame_unref(f->frame);
			if (n < 0)
				return 0;
			f->pending_frames = n;
			f->pending_pos = 0;
			if (n > 0)
				return 1;
			continue;
		}
		// A damaged frame (r is another error) is passed over too.
		if (r == AVERROR_EOF || f->eof)
			return 0;
		// More input.
		for (;;) {
			r = av_read_frame(f->fmt, f->pkt);
			if (r < 0) {
				f->eof = 1;
				avcodec_send_packet(f->dec, NULL);
				break;
			}
			if (f->pkt->stream_index == f->stream) {
				// A damaged packet is passed over.
				avcodec_send_packet(f->dec, f->pkt);
				av_packet_unref(f->pkt);
				break;
			}
			av_packet_unref(f->pkt);
		}
	}
}

// Fills `out` with up to `frames` stereo frames; returns how many (0 at the end).
int chippy_ff_read(chippy_ff *f, float *out, int frames) {
	int done = 0;
	while (done < frames) {
		if (f->pending_pos >= f->pending_frames && !refill(f))
			break;
		int n = f->pending_frames - f->pending_pos;
		if (n > frames - done)
			n = frames - done;
		memcpy(out + done * 2, f->pending + f->pending_pos * 2, (size_t)n * 2 * sizeof(float));
		f->pending_pos += n;
		done += n;
	}
	return done;
}

// Moves to `ms` milliseconds in; returns 0 on success.
int chippy_ff_seek(chippy_ff *f, int64_t ms) {
	AVStream *s = f->fmt->streams[f->stream];
	int64_t ts = av_rescale_q(ms, (AVRational){1, 1000}, s->time_base);
	if (av_seek_frame(f->fmt, f->stream, ts, AVSEEK_FLAG_BACKWARD) < 0)
		return -1;
	avcodec_flush_buffers(f->dec);
	swr_init(f->swr);
	f->eof = 0;
	f->pending_frames = f->pending_pos = 0;
	return 0;
}
