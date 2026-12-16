import assert from "node:assert/strict";
import { test } from "node:test";
import { createBrowserAudioOutput } from "../browser/audio-output.mjs";
import { AudioControl as C, AudioCounter as N, AudioState, audioTime, audioViews } from "../browser/audio-layout.mjs";
import { AudioPositionFlags } from "../js/abi.gen.mjs";

test("audio position advances through a page stall and stops at rendered PCM", (t) => {
  const sampleRate = 48000;
  let now = 1000;
  t.mock.method(performance, "now", () => now);
  let views;
  const producer = createBrowserAudioOutput({
    postMessage(message) {
      if (message.type === "create") views = audioViews(message.buffer);
    },
    close() {},
  }, { preferredSampleRate: sampleRate });
  t.after(() => producer.close());
  const stream = producer.create({ channelCount: 1 }, { stateChanged() {}, writable() {} });
  const { control, counters, history } = views;

  // Two seconds of actual output with a steady rate and 128-frame quanta.
  const quanta = 2 * sampleRate / 128;
  for (let i = 0; i < quanta; i++) {
    const start = BigInt(i * 128);
    const end = start + 128n;
    history.set([start, end, start, end], i * 4);
  }
  Atomics.store(counters, N.HistoryCount, BigInt(quanta));
  Atomics.store(control, C.State, AudioState.Running);
  assert.equal(stream.getPosition().framesPlayed, 0n, "waits for the first page clock sample");

  const sampleTime = audioTime();
  Atomics.store(counters, N.ClockFrame, 4800n);
  Atomics.store(counters, N.ClockTime, sampleTime);
  Atomics.store(counters, N.ClockUpdated, sampleTime);
  assert.equal(stream.getPosition().framesPlayed, 4800n);

  now += 1500;
  const stale = stream.getPosition();
  assert.equal(stale.framesPlayed, 76800n);
  assert.ok(stale.flags & AudioPositionFlags.Estimated);

  for (const state of [AudioState.Paused, AudioState.Blocked, AudioState.Interrupted]) {
    Atomics.store(control, C.State, state);
    now += 500;
    assert.equal(stream.getPosition().framesPlayed, stale.framesPlayed);
  }

  Atomics.store(control, C.State, AudioState.Running);
  assert.equal(stream.getPosition().framesPlayed, 96000n);
  now += 10000;
  assert.equal(stream.getPosition().framesPlayed, 96000n, "a stale running state cannot invent audio");
});
