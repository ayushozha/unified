# LNG-23 · Local Git inside the offline command image

Read Git stdin to EOF. Use the packaged /bin/git for subcommands and keep maintenance in the foreground. These adaptations apply to the temporary Git source tree. They preserve the v1 file-type behavior required by other packages.

[Measured results](../../records/LNG-23/02-experiment-and-benchmark.json). Verified all 128 Git blob IDs against independently encoded content across two runs. Both ordered output digests matched.
