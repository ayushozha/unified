"""Offline Qwen base and LoRA parameters shared by the CPU training examples."""

import hashlib
import os
from pathlib import Path

import torch
from peft import LoraConfig
from transformers import AutoModelForCausalLM, AutoTokenizer

MODEL_SHA = "fdf756fa7fcbe7404d5c60e26bff1a0c8b8aa1f72ced49e7dd0210fe288fb7fe"


def digest(model, trainable):
    checksum = hashlib.sha256()
    for name, p in model.named_parameters():
        if p.requires_grad == trainable:
            checksum.update(name.encode())
            checksum.update(p.detach().contiguous().view(torch.uint8).numpy())
    return checksum.hexdigest()


def load_model(seed):
    root = Path(os.environ["QWEN_ROOT"])
    with (root / "model.safetensors").open("rb") as source:
        if hashlib.file_digest(source, "sha256").hexdigest() != MODEL_SHA:
            raise ValueError("unexpected Qwen weights")
    torch.manual_seed(seed)
    tokenizer = AutoTokenizer.from_pretrained(
        root, local_files_only=True, trust_remote_code=False, padding_side="left"
    )
    model = AutoModelForCausalLM.from_pretrained(
        root, local_files_only=True, trust_remote_code=False, use_safetensors=True, dtype=torch.float32
    )
    return tokenizer, model


def lora_config():
    return LoraConfig(
        r=8,
        lora_alpha=16,
        task_type="CAUSAL_LM",
        target_modules=["q_proj", "k_proj", "v_proj", "o_proj", "gate_proj", "up_proj"],
    )
