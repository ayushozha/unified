#define _GNU_SOURCE
#include <errno.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <sched.h>
#include "pthread_impl.h"
#include "syscall.h"
#include "wasixv2_ext.h"
#include "wasixv2_vfork.h"

/* Linux clone() returns twice with the child running on a new stack, which
 * a wasm import cannot do. Threads go through the wasixv2 thread_spawn
 * extension instead, clone3 with a start record: the kernel creates the task
 * with the usual clone flag semantics (CLONE_PARENT_SETTID,
 * CLONE_CHILD_CLEARTID, ...), and the host starts a new instance of the
 * module on the same shared memory at the exported
 * wasixv2_thread_start(tid, arg), with __stack_pointer at the top of the
 * stack passed in clone_args and __tls_base at its tls (CLONE_SETTLS) or the
 * caller's. The C entry then only initializes a TLS block of its own and
 * calls func(arg).
 *
 * vfork-style clones (CLONE_VM | CLONE_VFORK, as posix_spawn makes) run
 * func in this instance as the child, on the caller's stack: the parent is
 * suspended until the child exits or execs (src/process/wasm32/vfork.c).
 *
 * Clones without CLONE_VM fork as _Fork does: clone returns twice in the
 * asyncify configuration, and the child calls func(arg) and exits with its
 * result, as a native clone's child does. The child runs on its copy of the
 * caller's stack, not on stack, since the kernel cannot start a forked child
 * on another stack (newsp). Either stack is in the child's own memory, so
 * only the addresses of the child's locals tell the difference. Elsewhere
 * the kernel fails the call with ENOSYS, as it does fork.
 *
 * Other clones with CLONE_VM, a process sharing the caller's memory without
 * being its thread or its vfork child, start through thread_spawn as threads
 * do: the kernel makes them a process of their own (CLONE_THREAD absent), and
 * the host starts them at wasixv2_thread_start on the same memory. Without
 * CLONE_SETTLS such a child keeps the caller's thread pointer, as on Linux:
 * it runs on the caller's TLS block (__tls_base), with the caller's struct
 * pthread, the restrictive context musl's clone() documents for CLONE_VM.
 *
 * In every case, the WASIX CLONE_SETTLS argument is the new task's
 * __tls_base, the wasm analogue of a thread pointer register; musl's tls
 * argument, its thread pointer, is translated. */

/* The first version of Linux's struct clone_args (CLONE_ARGS_SIZE_VER0). */
struct clone_args_v0 {
	uint64_t flags, pidfd, child_tid, parent_tid, exit_signal;
	uint64_t stack, stack_size, tls;
};
_Static_assert(sizeof(struct clone_args_v0) == 64, "CLONE_ARGS_SIZE_VER0");
_Static_assert(offsetof(struct clone_args_v0, pidfd) == 8, "clone_args.pidfd");
_Static_assert(offsetof(struct clone_args_v0, child_tid) == 16, "clone_args.child_tid");
_Static_assert(offsetof(struct clone_args_v0, parent_tid) == 24, "clone_args.parent_tid");
_Static_assert(offsetof(struct clone_args_v0, exit_signal) == 32, "clone_args.exit_signal");
_Static_assert(offsetof(struct clone_args_v0, stack) == 40, "clone_args.stack");
_Static_assert(offsetof(struct clone_args_v0, stack_size) == 48, "clone_args.stack_size");
_Static_assert(offsetof(struct clone_args_v0, tls) == 56, "clone_args.tls");

/* What the new task's entry needs, at the top of its stack; the host passes
 * only its address. */
struct start_block {
	int (*func)(void *);
	void *arg;
	void *tp;
	int flags;
};

hidden void __wasm_thread_init_tp(void *);
hidden void *__wasm_thread_tls_base(void *);

__wasixv2_export_wasixv2_thread_start_t __wasixv2_thread_start;

__WASIXV2_EXPORT(wasixv2_thread_start)
_Noreturn void __wasixv2_thread_start(int tid, unsigned long arg)
{
	struct start_block *b = (void *)arg;
	int (*func)(void *) = b->func;
	void *fa = b->arg;
	/* Only a task with a TLS block of its own initializes one: without
	 * CLONE_SETTLS it shares the caller's, which must stay as it is. */
	if (b->flags & CLONE_SETTLS) __wasm_thread_init_tp(b->tp);
	for (;;) __syscall(SYS_exit, func(fa));
}

int __clone(int (*func)(void *), void *stack, int flags, void *arg, ...)
{
	va_list ap;
	va_start(ap, arg);
	pid_t *ptid = va_arg(ap, pid_t *);
	void *tls = va_arg(ap, void *);
	pid_t *ctid = va_arg(ap, pid_t *);
	va_end(ap);

	if ((flags & (CLONE_VM|CLONE_VFORK|CLONE_THREAD)) == (CLONE_VM|CLONE_VFORK))
		return __wasixv2_vfork_call(func, arg, (unsigned)flags
			& ~(CLONE_SETTLS|CLONE_PARENT_SETTID|CLONE_CHILD_SETTID|CLONE_CHILD_CLEARTID));
	void *tls_base = (flags & CLONE_SETTLS) ? __wasm_thread_tls_base(tls) : 0;
	if (!(flags & CLONE_VM)) {
		long r = __syscall(SYS_clone, flags, 0, ptid, tls_base, ctid);
		if (r) return r;
		if (flags & CLONE_SETTLS) __wasm_thread_init_tp(tls);
		for (;;) __syscall(SYS_exit, func(arg));
	}
	/* clone() stores a CLONE_PIDFD descriptor through ptid, so it refuses
	 * CLONE_PARENT_SETTID with it; clone3 would write both there. A task
	 * on the caller's memory needs a stack of its own, checked before its
	 * start block is written. */
	if ((flags & (CLONE_PIDFD|CLONE_PARENT_SETTID)) == (CLONE_PIDFD|CLONE_PARENT_SETTID)
	    || !stack)
		return -EINVAL;
	/* The start block sits at the top of the new stack; the task's stack
	 * begins below it, 16-byte aligned. */
	uintptr_t sp = (uintptr_t)stack - sizeof(struct start_block);
	sp &= -(uintptr_t)16;
	struct start_block *b = (void *)sp;
	b->func = func;
	b->arg = arg;
	b->tp = tls;
	b->flags = flags;
	/* clone() conveys only the top of the stack, which is all the host
	 * uses: the 16 bytes below it stand for the stack. */
	/* clone3 refuses CLONE_DETACHED, which clone() ignores and musl's
	 * pthread_create passes. */
	struct clone_args_v0 ca = {
		.flags = (unsigned)flags & ~(CSIGNAL|CLONE_DETACHED),
		.pidfd = (flags & CLONE_PIDFD) ? (uintptr_t)ptid : 0,
		.child_tid = (uintptr_t)ctid,
		.parent_tid = (uintptr_t)ptid,
		.exit_signal = flags & CSIGNAL,
		.stack = sp - 16,
		.stack_size = 16,
		.tls = (uintptr_t)tls_base,
	};
	/* A thread, and a child of the caller's parent, report their end as
	 * the caller's thread group does: clone() ignores the exit signal for
	 * them, and clone3 refuses one. */
	if (flags & (CLONE_THREAD|CLONE_PARENT)) ca.exit_signal = 0;
	struct __wasixv2_thread_start start = { .arg = sp };
	return __wasixv2_ext_thread_spawn(&ca, sizeof ca, &start, sizeof start);
}
