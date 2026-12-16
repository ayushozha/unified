#include "syscalls.h"

#define PROT_READ 1
#define PROT_WRITE 2
#define MAP_SHARED 1
#define O_RDWR 2

static int same(const char *left, const char *right, usize len) {
    for (usize i = 0; i < len; ++i)
        if (left[i] != right[i]) return 0;
    return 1;
}

int wlk_main(long *stack) {
    long argc = stack[0];
    char **argv = (char **)&stack[1];
    if (argc != 2) return 64;

    long fd = syscall4(SYS_openat, -100, (long)argv[1], 0, 0);
    if (fd < 0) return 70;
    isize mapped = syscall6(9, 0, 4096, PROT_READ, MAP_SHARED, fd, 0);
    if (mapped < 0) return 71;
    if (!same((const char *)mapped, "mmap fixture\n", 13)) return 72;
    put_str("file-mmap-shared-readonly=ok\n");
    syscall2(11, mapped, 4096); /* munmap */

    isize denied = syscall6(9, 0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    syscall1(SYS_close, fd);
    if (denied != -13) return 73; /* EACCES on an O_RDONLY descriptor */
    put_str("file-mmap-shared-rdonly-write=EACCES\n");

    fd = syscall4(SYS_openat, -100, (long)argv[1], O_RDWR, 0);
    if (fd < 0) return 74;
    isize writable = syscall6(9, 0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (writable < 0) return 82;
    /* The mapping is the file: a store is what a read of the descriptor returns. */
    ((volatile char *)writable)[0] = 'M';
    char first = 0;
    if (syscall4(17, fd, (long)&first, 1, 0) != 1 || first != 'M') return 83;
    syscall2(11, writable, 4096);
    syscall1(SYS_close, fd);
    put_str("file-mmap-shared-writable=ok\n");
    return 0;
}
