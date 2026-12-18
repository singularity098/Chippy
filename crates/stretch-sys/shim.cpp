// A C face for Signalsmith Stretch, on interleaved stereo (or mono) float
// samples.
#include <signalsmith-stretch.h>

#include <cstddef>

namespace {

// Indexes an interleaved buffer as channels of samples.
struct Interleaved {
    float *data;
    int channels;
    struct Channel {
        float *data;
        int channel, stride;
        float &operator[](int i) { return data[i * stride + channel]; }
        const float &operator[](int i) const { return data[i * stride + channel]; }
    };
    Channel operator[](int c) { return Channel{data, c, channels}; }
};

}  // namespace

struct chippy_stretch {
    signalsmith::stretch::SignalsmithStretch<float> s;
    int channels;
};

extern "C" {

chippy_stretch *chippy_stretch_new(int channels, float rate) {
    auto *h = new chippy_stretch;
    h->channels = channels;
    // The default preset's blocks (120 ms, every 30 ms), with the work of
    // each block spread over the calls between them: steady in a sound
    // callback, without a spike every 30 ms.
    h->s.presetDefault(channels, rate, true);
    return h;
}

void chippy_stretch_free(chippy_stretch *h) { delete h; }

void chippy_stretch_reset(chippy_stretch *h) { h->s.reset(); }

// tonality_limit: a fraction of the sample rate above which frequencies
// are moved rather than scaled (0: none).
void chippy_stretch_set_transpose(chippy_stretch *h, double semitones, double tonality_limit) {
    h->s.setTransposeSemitones(float(semitones), float(tonality_limit));
}

// Keeps the formants where they were through a pitch shift, the base
// frequency found from the sound.
void chippy_stretch_set_formant_compensation(chippy_stretch *h, int on) {
    h->s.setFormantFactor(1, on != 0);
    h->s.setFormantBase(0);
}

int chippy_stretch_input_latency(const chippy_stretch *h) { return h->s.inputLatency(); }

int chippy_stretch_output_latency(const chippy_stretch *h) { return h->s.outputLatency(); }

void chippy_stretch_seek(chippy_stretch *h, float *input, int frames, double rate) {
    h->s.seek(Interleaved{input, h->channels}, frames, rate);
}

void chippy_stretch_process(chippy_stretch *h, float *input, int in_frames, float *output, int out_frames) {
    h->s.process(Interleaved{input, h->channels}, in_frames, Interleaved{output, h->channels}, out_frames);
}

}  // extern "C"
