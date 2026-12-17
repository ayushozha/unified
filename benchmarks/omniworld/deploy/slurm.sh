#!/bin/sh
# One synchronous task owns the JSON pipes. Never use a pseudo-terminal here.
set -eu
case $# in
    0|1) ;;
    *) echo "usage - slurm.sh [absolute-path-to-worker.sif]" >&2; exit 2 ;;
esac
here=$(CDPATH='' cd -P "$(dirname "$0")" && pwd)
threads=${SLURM_CPUS_PER_TASK:-1}
case $threads in
    0*|*[!0-9]*) echo "invalid SLURM_CPUS_PER_TASK" >&2; exit 2 ;;
esac
if [ "$#" -eq 0 ]; then
    test -x "$here/wasmer8-omniworld" && test -d "$here/fixtures" || exit 2
    set -- /usr/bin/env -i "RAYON_NUM_THREADS=$threads" UNIFIED_OMNI_SCRATCH=/tmp \
        "UNIFIED_OMNI_FIXTURES=$here/fixtures" "$here/wasmer8-omniworld" --chronolab
else
    case $1 in
        /*) test -f "$1" || exit 2 ;;
        *) echo "supply an absolute image path visible on the compute node" >&2; exit 2 ;;
    esac
    runtime=$(command -v apptainer)
    # Run mktemp on the compute node. The contained session filesystem can
    # be too small for a full Python compilation and its native extensions.
    set -- /bin/sh -ec '
        umask 077
        work=$(mktemp -d /tmp/unified-worker.XXXXXXXXXX)
        cleanup() { rm -rf -- "$work"; }
        trap cleanup 0
        runtime=$1
        shift
        "$runtime" exec --workdir "$work" "$@"
    ' unified-apptainer "$runtime" --cleanenv --containall --pwd /tmp \
        --env "RAYON_NUM_THREADS=$threads" --env UNIFIED_OMNI_SCRATCH=/tmp \
        --env UNIFIED_OMNI_FIXTURES=/fixtures "$1" /wasmer8-omniworld --chronolab
fi
unset SLURM_UNBUFFEREDIO SLURM_LABELIO
exec srun --nodes=1 --ntasks=1 --exact --cpus-per-task="$threads" --input=0 --export=NONE "$@"
