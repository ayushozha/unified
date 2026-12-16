"""One real CPU GRPO update with a two-turn Wasmer environment and constrained Qwen actions."""

import hashlib
import json
import math
import os
import tempfile
from functools import partial
from importlib.metadata import version
from pathlib import Path

import torch
from datasets import Dataset
from peft import LoraConfig
from transformers import AutoModelForCausalLM, AutoTokenizer
from trl import GRPOConfig, GRPOTrainer
from wasmer_rl import Program
from wasmer_rl.trl import WasmerEnvironment

MODEL_SHA = "fdf756fa7fcbe7404d5c60e26bff1a0c8b8aa1f72ced49e7dd0210fe288fb7fe"
EPISODE = Path(__file__).resolve().parents[2] / "world/tests/fixtures/episode.wat"
GROUP = 8
SEED = 17


def digest(model, trainable):
    checksum = hashlib.sha256()
    for name, p in model.named_parameters():
        if p.requires_grad == trainable:
            checksum.update(name.encode())
            checksum.update(p.detach().contiguous().view(torch.uint8).numpy())
    return checksum.hexdigest()


def run():
    root = Path(os.environ["QWEN_ROOT"])
    with (root / "model.safetensors").open("rb") as source:
        if hashlib.file_digest(source, "sha256").hexdigest() != MODEL_SHA:
            raise ValueError("unexpected Qwen weights")
    torch.manual_seed(SEED)
    tokenizer = AutoTokenizer.from_pretrained(
        root, local_files_only=True, trust_remote_code=False, padding_side="left"
    )
    model = AutoModelForCausalLM.from_pretrained(
        root, local_files_only=True, trust_remote_code=False, use_safetensors=True, dtype=torch.float32
    )
    world = Program(EPISODE.read_bytes()).create()
    observed = []
    allowed = [tokenizer.encode(str(i), add_special_tokens=False) for i in range(2)]
    if any(len(a) != 1 for a in allowed):
        raise ValueError("one token per legal action required")
    choices = torch.tensor([a[0] for a in allowed])

    @torch.no_grad()
    def rollout(prompts, trainer):
        # Sample both choices from model logits. The second sees the first observation.
        histories = [list(prompt) for prompt in prompts]
        for turn in range(2):
            rows = [
                tokenizer.apply_chat_template(p, tokenize=False, add_generation_prompt=True)
                for p in histories
            ]
            batch = tokenizer(rows, padding=True, add_special_tokens=False, return_tensors="pt")
            scores = trainer.model(**batch, logits_to_keep=1, use_cache=False).logits[:, -1, choices]
            policy = scores.float().log_softmax(-1)
            actions = torch.multinomial(policy.exp(), 1)
            logprobs = policy.gather(1, actions).tolist()
            ids = choices[actions].tolist()
            for h, env, action in zip(
                histories, trainer.environments, actions.flatten().tolist(), strict=True
            ):
                outcome = env.step(action)
                h.extend(
                    [
                        {"role": "assistant", "content": str(action)},
                        {"role": "user", "content": outcome + "\nChoose 0 or 1."},
                    ]
                )
            observed.append(actions.flatten().tolist())
        # Score the final decision with the complete episode reward.
        prompt_ids = [
            ids[mask.bool()].tolist() for ids, mask in zip(batch.input_ids, batch.attention_mask, strict=True)
        ]
        return {"prompt_ids": prompt_ids, "completion_ids": ids, "logprobs": logprobs}

    lora = LoraConfig(
        r=8,
        lora_alpha=16,
        task_type="CAUSAL_LM",
        target_modules=["q_proj", "k_proj", "v_proj", "o_proj", "gate_proj", "up_proj"],
    )
    dataset = Dataset.from_list(
        [{"prompt": [{"role": "user", "content": "Choose 0 or 1. Maximize total reward."}], "seed": 4}]
    )
    with tempfile.TemporaryDirectory() as directory:
        config = GRPOConfig(
            output_dir=directory,
            use_cpu=True,
            bf16=False,
            fp16=False,
            max_steps=1,
            per_device_train_batch_size=GROUP,
            num_generations=GROUP,
            max_completion_length=1,
            gradient_checkpointing=False,
            save_strategy="no",
            report_to="none",
            disable_tqdm=True,
            learning_rate=5e-5,
            lr_scheduler_type="cosine",
            loss_type="grpo",
            seed=SEED,
            logging_steps=1,
        )
        trainer = GRPOTrainer(
            model=model,
            args=config,
            processing_class=tokenizer,
            train_dataset=dataset,
            peft_config=lora,
            environment_factory=partial(WasmerEnvironment, world, actions=2, max_turns=2),
            rollout_func=rollout,
        )
        frozen = digest(trainer.model, False)
        before = digest(trainer.model, True)
        print("Starting CPU GRPO", trainer.model.get_nb_trainable_parameters(), flush=True)
        stats = trainer.train()
        log = next(row for row in trainer.state.log_history if "grad_norm" in row)
        gradient = float(log["grad_norm"])
        after = digest(trainer.model, True)
        rewards = [env.get_reward() for env in trainer.environments]
        if (
            len(observed) != 2
            or len(rewards) != GROUP
            or rewards != [sum(pair) for pair in zip(*observed, strict=True)]
            or len(set(rewards)) < 2
            or not math.isfinite(gradient)
            or gradient <= 0
            or float(log["rewards/WasmerEnvironment/mean"]) != sum(rewards) / GROUP
            or trainer.model.device.type != "cpu"
            or trainer.state.global_step != 1
            or frozen != digest(trainer.model, False)
            or before == after
        ):
            raise RuntimeError("training or reward parity failed")
        print(
            json.dumps(
                {
                    "step": trainer.state.global_step,
                    "method": "CPU GRPO on two legal digit actions per guest, optimized on the final decision with the complete episode reward",
                    "model_sha256": MODEL_SHA,
                    "versions": {
                        name: version(name)
                        for name in (
                            "torch",
                            "trl",
                            "transformers",
                            "datasets",
                            "accelerate",
                            "peft",
                            "gymnasium",
                        )
                    },
                    "device": trainer.model.device.type,
                    "trainable": trainer.model.get_nb_trainable_parameters()[0],
                    "seed": SEED,
                    "gradient_norm": gradient,
                    "reward_mean": float(log["rewards/WasmerEnvironment/mean"]),
                    "train_seconds": stats.metrics["train_runtime"],
                    "actions": observed,
                    "rewards": rewards,
                    "base": frozen,
                    "adapter_before": before,
                    "adapter_after": after,
                }
            )
        )


if __name__ == "__main__":
    run()
