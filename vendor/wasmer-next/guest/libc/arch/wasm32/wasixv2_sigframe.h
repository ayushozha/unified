#ifndef _WASIXV2_SIGFRAME_H
#define _WASIXV2_SIGFRAME_H

#include "wasixv2_ext.h"

/* libc's per-frame state, in the uc_mcontext.__gregs slots from WASM_MC_GUEST
 * on, which the host writes as zero and never reads. */
#define WASM_MC_INCP (WASM_MC_GUEST + 0)	/* the interrupted context was in a
					 * cancellation point */

#endif
