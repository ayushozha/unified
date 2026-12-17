"""Compare full and selective reset of the same private Linux images."""

from linux_images import compare, summary
from measure import save


def main():
    before, after, checks = compare("private", "dirty")
    checks.append(
        {
            "name": "Selective rewind and page walk",
            "passed": all(len(r["reset"]) == 10001 and len(r["walk"]) == 1001 for r in after),
            "detail": "The Rust trial rejects full fallback or any count other than three discarded host pages at every selective rewind. Check all three mutations every time. Also check every page in 1,001 steps per guest.",
        }
    )
    save(
        "CHK-11",
        __file__,
        summary(before),
        summary(after),
        checks,
        "Sequential 1 GiB, two-vCPU ARM Linux guests under HVF in full, selective, selective, full order. Each runs 32 branches of a 4 MiB image. Rotate across branches and restore three writes per step. Warm step includes writes and three reads after reset. Walk also reads every page. Process launch, initial probe, SHA-256 and serial output excluded from hot steps. Linux counters are in KiB. Darwin counters describe each entire guest process in bytes. Functional PASS requires correct page counts, not a speed target.",
    )


if __name__ == "__main__":
    main()
