# RT-01l · Four-pass repeat

The repeat improved both dynamic imports against the combined parent in every pass. Both still took longer than alpha 5. The earlier typed addition regression did not repeat consistently. The basic dynamic guest call lost all four passes against main, with 9.63% more time in the overall estimate. It was inconclusive against the combined parent.

The same frozen binaries ran again in the `callconfirm` comparison. The first study also included RT-01m. This repeat kept RT-01m out and included RT-01n as the last build in the forward order. All four passes used 40 samples, half a second of warmup and two seconds of measurement per case. The order reversed every other pass. Times below are nanoseconds per call.

| Case | Combined parent | RT-01l | Change vs parent | Alpha 5 | Change vs alpha 5 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Dynamic import | 29.642 | 28.013 | -5.50% (win) | 27.490 | +1.90% (loss) |
| Dynamic import with environment | 30.484 | 29.064 | -4.66% (win) | 28.383 | +2.40% (loss) |
| Typed addition | 13.524 | 13.597 | +0.54% (unclear) | 13.737 | -1.02% (win) |
| Basic dynamic guest call | 41.283 | 44.787 | +8.49% (unclear) | 36.661 | +22.16% (loss) |

The primary result holds across eight passes in two studies. The comparison with alpha 5 was inconclusive for the ordinary import in the first study. The positive result is limited to the change against the combined parent.

Across 22 cases this repeat found three wins, no losses and 19 inconclusive results against the parent. Against alpha 5 there were six wins, ten losses and six inconclusive results. Against Unified main there were 15 wins, one loss and six inconclusive results.

See the [three comparisons](confirmation-comparisons.csv), [160 batch averages per case](confirmation-batches.csv) and [sampled process memory](confirmation-process-memory.csv). The original experiment and its limitations remain on record. Run `bash records/RT-01l/confirm.sh` with the frozen local bundle. Use `--check-inputs` to verify the manifests without timing. Approval remains closed.
