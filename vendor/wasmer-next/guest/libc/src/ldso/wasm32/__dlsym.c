#include <dlfcn.h>
#include <stdint.h>
#include "dynlink.h"
#include "wasixv2_ext.h"

hidden int __wasixv2_dl_lock(void);
hidden void __wasixv2_dl_unlock(int);
hidden void __wasixv2_dl_error(long, char *, size_t);

hidden void *__dlsym(void *restrict handle, const char *restrict name, void *restrict ra)
{
	(void)ra;
	char error[1024] = {0};
	unsigned long address = 0;
	/* RTLD_DEFAULT is (void *)0, the host's WASIXV2_DL_DEFAULT; RTLD_NEXT is
	 * (void *)-1, mapped explicitly so its sentinel does not depend on the
	 * pointer width. The host refuses RTLD_NEXT while libc passes no caller
	 * address. */
	__wasixv2_dl_handle_t h = handle == RTLD_NEXT
		? WASIXV2_DL_NEXT
		: (__wasixv2_dl_handle_t)(uintptr_t)handle;
	int cs = __wasixv2_dl_lock();
	long r = __wasixv2_ext_dl_sym(h, name, 0, &address, error, sizeof error);
	if (r < 0) {
		__wasixv2_dl_error(r, error, sizeof error);
		address = 0;
	}
	__wasixv2_dl_unlock(cs);
	return (void *)address;
}

#if _REDIR_TIME64
weak_alias(__dlsym, __dlsym_redir_time64);
#endif
