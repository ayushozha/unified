# Unified

**A high-performance WebAssembly runtime for AI workloads · Work in progress**

Unified explores how to run thousands of isolated simulations, pause them, and resume from saved state. The goal is to let a single machine explore many possible outcomes without starting a fresh process for every decision.

## One checkpoint, many possible futures

Imagine a robot learning to pick up a part. Just before it closes its gripper, save the simulation. Try a different grip in each copy, compare the rewards, then replay the attempt that failed.

That loop connects three parts of the project.

1. **Save and restore state.** A checkpoint preserves execution state, including [mutable WebAssembly globals](records/CHK-02/03-blast-radius.md) that the program does not expose.
2. **Run independent trials.** The [reinforcement learning benchmarks](benchmarks/rl-bench/) explore the cost of running many environments. [Forge-1M](benchmarks/forge-1m/) uses a simulated robot arm.
3. **Inspect a run.** [Event recording](records/DET-05/) captures a bounded trace. Applications still need to capture any guest memory the trace references.

## Sharing a model server

When many simulations ask a large language model (LLM) for a decision at once, the inference bridge can group compatible requests into batches.

In a [five-round experiment](records/ACC-01/03-blast-radius.md), 30,000 simulated environments sent requests at the same time. A local stand-in answered the requests. The test measured client overhead and excluded GPU inference.

| Client | HTTP calls accepted | Answers per second | Client CPU time |
| --- | ---: | ---: | ---: |
| Client limited to 256 concurrent calls | 30,000 | 9,208 | 1.86 s |
| Unified inference bridge | 1,964 | 8,873 | 1.18 s |

Batching cut HTTP calls by **93%** and used less client CPU time. The concurrency-limited client answered slightly more requests per second. A failed batch can also affect several environments at once.

[Inspect the benchmark script](benchmarks/wlk/inference_bridge.py) · [Read the measurements](records/ACC-01/02-experiment-and-benchmark.json)

## Research directions

| Area | Goal |
| --- | --- |
| AI and machine learning | Run parallel reinforcement learning (RL) trials and evaluate agents against repeatable scenarios. |
| Real-time simulation | Measure rare delays in control loops and reduce missed deadlines. Hard real-time guarantees remain an open problem. |
| High-performance computing (HPC) | Scale independent simulations across cores and measure memory use as the number of trials grows. |
| Durable execution | Recover long-running jobs from checkpoints and recorded events after an interruption. End-to-end recovery is still in development. |

## Explore the project

Start with the [robot simulation guide](benchmarks/forge-1m/README.md) or [latency measurement guide](benchmarks/latency/README.md). The [implementation tracker](knowledge-base/repo-gap-audit.md) separates validated work from prototypes and planned capabilities.

For a deeper look, read the [specification](SPECIFICATION.md), [experiment records](records/), and [contributor guide](AGENTS.md).
