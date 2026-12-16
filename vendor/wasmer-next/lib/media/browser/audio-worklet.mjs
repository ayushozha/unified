import { AudioControl as C, AudioCounter as N, AudioState, audioViews, notifyWritable } from "./audio-layout.mjs";

class MediaAudioProcessor extends AudioWorkletProcessor {
  constructor({ processorOptions: { buffer, capacity, channels, streamRate, threshold } }) {
    super();
    Object.assign(this, audioViews(buffer), { capacity, channels, threshold });
    this.ratio = streamRate / sampleRate;
    this.phase = 0;
    this.starving = false;
    this.seenDiscard = 0;
  }

  process(_inputs, [output]) {
    const { control, counters, history, samples, capacity, channels } = this;
    if (Atomics.load(control, C.Closed)) return false;
    const block = output[0]?.length ?? 0;
    const read = Atomics.load(control, C.Read);
    const discardVersion = Atomics.load(control, C.DiscardSequence);
    const discard = Atomics.load(control, C.Discard);
    const write = Atomics.load(control, C.Write);
    const discarded = !(discardVersion & 1) && discardVersion !== this.seenDiscard &&
      discardVersion === Atomics.load(control, C.DiscardSequence) && ((discard - read) >>> 0) <= ((write - read) >>> 0);
    let nextRead = read;
    if (discarded) {
      nextRead = discard;
      this.seenDiscard = discardVersion;
      this.phase = 0;
    }
    const active = Atomics.load(control, C.State) === AudioState.Running;
    const gain = Atomics.load(control, C.Gain) / 65536;
    const available = (write - nextRead) >>> 0;
    let consumed = 0;
    let produced = 0;
    if (active) {
      for (; produced < block && consumed < available; produced++) {
        const index = ((nextRead + consumed) >>> 0) % capacity * channels;
        const nextIndex = ((nextRead + consumed + 1) >>> 0) % capacity * channels;
        for (let channel = 0; channel < channels; channel++) {
          const value = samples[index + channel];
          const next = consumed + 1 < available ? samples[nextIndex + channel] : value;
          output[channel][produced] = (value + (next - value) * this.phase) * gain;
        }
        const phase = this.phase + this.ratio;
        const advance = Math.floor(phase);
        consumed += Math.min(advance, available - consumed);
        this.phase = phase - advance;
      }
    }
    nextRead = (nextRead + consumed) | 0;
    const missing = active ? block - produced : 0;
    if (missing) this.phase = 0;
    if (!consumed && !missing && !discarded) {
      this.starving = false;
      return true;
    }

    Atomics.add(control, C.RenderSequence, 1);
    if (consumed) {
      const number = Atomics.load(counters, N.HistoryCount);
      const entry = Number(number % BigInt(history.length / 4)) * 4;
      const rendered = Atomics.load(counters, N.Rendered);
      Atomics.store(history, entry, BigInt(currentFrame));
      Atomics.store(history, entry + 1, BigInt(currentFrame + produced));
      Atomics.store(history, entry + 2, rendered);
      Atomics.store(history, entry + 3, rendered + BigInt(consumed));
      Atomics.store(counters, N.Rendered, rendered + BigInt(consumed));
      Atomics.store(counters, N.HistoryCount, number + 1n);
    }
    if (missing) {
      Atomics.add(counters, N.UnderrunFrames, BigInt(missing));
      if (!this.starving) Atomics.add(control, C.Underruns, 1);
    }
    this.starving = missing > 0;
    Atomics.store(control, C.Read, nextRead);
    Atomics.add(control, C.RenderSequence, 1);

    const free = capacity - ((Atomics.load(control, C.Write) - nextRead) >>> 0);
    if (active && free >= this.threshold) notifyWritable(control);
    return true;
  }
}

registerProcessor("wasmer-media-audio", MediaAudioProcessor);
