"""Immutable resource settings for numeric worlds and offline commands."""

from dataclasses import dataclass

from ._native import CommandWorld, Program, World


@dataclass(frozen=True, slots=True, kw_only=True)
class WorldConfig:
    """Reject limits the selected runtime cannot enforce."""

    pages: int | None = None
    fuel: int | None = None
    timeout_ms: int | None = None
    output_bytes: int | None = None
    manifest: str | None = None

    def __post_init__(self):
        for field in ("pages", "fuel", "timeout_ms", "output_bytes"):
            value = getattr(self, field)
            if value is not None and (type(value) is not int or value < (0 if field == "output_bytes" else 1)):
                raise ValueError(f"invalid {field}")
        if self.manifest is not None and not isinstance(self.manifest, str):
            raise TypeError("manifest must be JSON text")

    def compile(self, source: bytes | str) -> Program:
        """Compile a numeric guest. These guests have no filesystem or network."""
        if self.output_bytes is not None or self.manifest is not None:
            raise ValueError("output and permission settings require a command sandbox")
        builder = World.builder(source)
        if self.pages is not None:
            builder = builder.pages(self.pages)
        if self.fuel is not None:
            builder = builder.fuel(self.fuel)
        if self.timeout_ms is not None:
            builder = builder.timeout_ms(self.timeout_ms)
        return builder.compile()

    def create(self, source: bytes | str) -> World:
        return self.compile(source).create()

    def sandbox(self, packages: list[bytes], *, dependencies: dict[str, bytes] | None = None) -> CommandWorld:
        """Start an offline environment. Per-module caps cannot bound a process tree."""
        if self.pages is not None or self.fuel is not None:
            raise ValueError("pages and fuel require a numeric world")
        options = {}
        if self.timeout_ms is not None:
            options["timeout_ms"] = self.timeout_ms
        if self.output_bytes is not None:
            options["output_bytes"] = self.output_bytes
        return World.sandbox(packages, dependencies=dependencies, manifest=self.manifest, **options)
