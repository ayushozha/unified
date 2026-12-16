#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/capability.h>
#include <sched.h>
#include <stdio.h>
#include <string.h>
#include <sys/file.h>
#include <sys/inotify.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/statfs.h>
#include <sys/syscall.h>
#include <sys/sysinfo.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc != 2) return 64;
    const char *path = argv[1];

    struct utsname name;
    int rc = uname(&name);
    printf("uname=%d %s %s\n", rc, name.sysname, name.machine);

    int fd = creat(path, 0600);
    printf("creat=%s\n", fd >= 0 ? "ok" : "failed");
    printf("write=%zd\n", write(fd, "abc", 3));
    printf("fadvise=%d\n", posix_fadvise(fd, 0, 0, POSIX_FADV_SEQUENTIAL));
    struct stat st;
    fstat(fd, &st);
    printf("creat-mode=%o\n", st.st_mode & 0777);

    struct statfs fs;
    rc = statfs(path, &fs);
    printf("statfs=%d bsize=%s namelen=%s\n", rc, fs.f_bsize > 0 ? "ok" : "bad",
           fs.f_namelen > 0 ? "ok" : "bad");
    struct statfs ffs;
    rc = fstatfs(fd, &ffs);
    printf("fstatfs=%d same=%d\n", rc, ffs.f_type == fs.f_type && ffs.f_bsize == fs.f_bsize);
    close(fd);

    struct __user_cap_header_struct header = {_LINUX_CAPABILITY_VERSION_3, 0};
    struct __user_cap_data_struct data[2];
    printf("capget=%ld\n", syscall(SYS_capget, &header, data));

    cpu_set_t set;
    CPU_ZERO(&set);
    rc = sched_getaffinity(0, sizeof(set), &set);
    printf("sched-getaffinity=%d cpus=%s\n", rc, CPU_COUNT(&set) > 0 ? "ok" : "bad");
    printf("sched-getaffinity-raw-aligned=%d\n",
           (int)(syscall(SYS_sched_getaffinity, 0, sizeof(set), &set) % 8 == 0));

    struct sysinfo info;
    rc = sysinfo(&info);
    printf("sysinfo=%d unit=%s ram=%s\n", rc, info.mem_unit >= 1 ? "ok" : "bad",
           info.totalram > 0 ? "ok" : "bad");

    /* A busy loop is charged to this process, not to whoever runs the syscalls for it. */
    struct timespec wall0, wall, cpu0, cpu, thread0, thread;
    clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &cpu0);
    clock_gettime(CLOCK_THREAD_CPUTIME_ID, &thread0);
    clock_gettime(CLOCK_MONOTONIC, &wall0);
    volatile unsigned long spin = 0;
    do {
        for (int i = 0; i < 100000; ++i) spin++;
        clock_gettime(CLOCK_MONOTONIC, &wall);
    } while ((wall.tv_sec - wall0.tv_sec) * 1000 + (wall.tv_nsec - wall0.tv_nsec) / 1000000 < 200);
    clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &cpu);
    clock_gettime(CLOCK_THREAD_CPUTIME_ID, &thread);
    long cpu_ms = (cpu.tv_sec - cpu0.tv_sec) * 1000 + (cpu.tv_nsec - cpu0.tv_nsec) / 1000000;
    long thread_ms =
        (thread.tv_sec - thread0.tv_sec) * 1000 + (thread.tv_nsec - thread0.tv_nsec) / 1000000;
    printf("process-cputime=%s thread-cputime=%s\n", cpu_ms >= 100 ? "ok" : "low",
           thread_ms >= 100 ? "ok" : "low");

    struct rusage usage;
    rc = getrusage(RUSAGE_SELF, &usage);
    printf("getrusage=%d utime=%s maxrss=%s\n", rc, usage.ru_utime.tv_sec * 1000 + usage.ru_utime.tv_usec / 1000 >= 100 ? "ok" : "low",
           usage.ru_maxrss > 0 ? "ok" : "bad");
    printf("getrusage-thread=%d\n", getrusage(RUSAGE_THREAD, &usage));

    printf("set-name=%d\n", prctl(PR_SET_NAME, "wlk-misc"));
    char comm[16] = {0};
    rc = prctl(PR_GET_NAME, comm);
    printf("get-name=%d %s\n", rc, comm);
    printf("set-pdeathsig=%d\n", prctl(PR_SET_PDEATHSIG, 9));
    int sig = 0;
    rc = prctl(PR_GET_PDEATHSIG, &sig);
    printf("get-pdeathsig=%d %d\n", rc, sig);
    printf("get-dumpable=%d\n", prctl(PR_GET_DUMPABLE));

    unsigned char vec[1];
    void *page = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    *(volatile char *)page = 1;
    rc = mincore(page, 4096, vec);
    printf("mincore=%d resident=%d\n", rc, vec[0] & 1);
    printf("membarrier-query=%s\n", syscall(SYS_membarrier, 0, 0, 0) >= 0 ? "ok" : "bad");
    /* Naming an anonymous mapping (PartitionAlloc, V8) changes only the native address space. */
    rc = prctl(PR_SET_VMA, PR_SET_VMA_ANON_NAME, page, 4096, "wlk-misc");
    printf("set-vma-name=%s\n", rc == 0 || errno == EINVAL ? "ok" : "bad");
    printf("capbset-read=%d\n", prctl(PR_CAPBSET_READ, CAP_SYS_ADMIN) >= 0);

    fd = open(path, O_RDWR);
    printf("fsync=%d fdatasync=%d\n", fsync(fd), fdatasync(fd));
    printf("flock=%d unlock=%d\n", flock(fd, LOCK_EX | LOCK_NB), flock(fd, LOCK_UN));
    /* SQLite's POSIX record locks: a child sees the parent's write lock and cannot take it. */
    struct flock lock = {.l_type = F_WRLCK, .l_whence = SEEK_SET, .l_start = 1, .l_len = 2};
    printf("setlk=%d\n", fcntl(fd, F_SETLK, &lock));
    fflush(stdout);
    pid_t child = fork();
    if (child == 0) {
        struct flock probe = {.l_type = F_WRLCK, .l_whence = SEEK_SET, .l_start = 0, .l_len = 0};
        int got = fcntl(fd, F_GETLK, &probe);
        struct flock take = {.l_type = F_RDLCK, .l_whence = SEEK_SET, .l_start = 2, .l_len = 1};
        errno = 0;
        int taken = fcntl(fd, F_SETLK, &take);
        printf("child-getlk=%d type=%s start=%lld len=%lld pid=%s setlk=%d %s\n", got,
               probe.l_type == F_WRLCK ? "wr" : "other", (long long)probe.l_start,
               (long long)probe.l_len, probe.l_pid == getppid() ? "parent" : "other", taken,
               errno == EAGAIN || errno == EACCES ? "busy" : "other");
        fflush(stdout);
        _exit(0);
    }
    waitpid(child, NULL, 0);
    lock.l_type = F_UNLCK;
    printf("unlk=%d\n", fcntl(fd, F_SETLK, &lock));
    close(fd);
    errno = 0;
    int nice = getpriority(PRIO_PROCESS, 0);
    printf("getpriority=%d errno=%d\n", nice, errno);
    printf("setpriority=%d\n", setpriority(PRIO_PROCESS, 0, nice));
    uid_t ruid, euid, suid;
    rc = getresuid(&ruid, &euid, &suid);
    printf("getresuid=%d same=%d\n", rc, ruid == getuid() && euid == geteuid());
    gid_t rgid, egid, sgid;
    rc = getresgid(&rgid, &egid, &sgid);
    printf("getresgid=%d same=%d\n", rc, rgid == getgid() && egid == getegid());
    /* Descriptor limits are WLK's: one the guest sets is the one reported and enforced. */
    struct rlimit nofile;
    getrlimit(RLIMIT_NOFILE, &nofile);
    nofile.rlim_cur = 40;
    printf("setrlimit-nofile=%d\n", setrlimit(RLIMIT_NOFILE, &nofile));
    struct rlimit seen_limit;
    getrlimit(RLIMIT_NOFILE, &seen_limit);
    int highest = -1, dup_fd;
    while ((dup_fd = dup(0)) >= 0) highest = dup_fd;
    printf("getrlimit-nofile=%lu highest-fd=%d emfile=%d\n", (unsigned long)seen_limit.rlim_cur,
           highest, errno == EMFILE);
    for (int closing = 3; closing <= highest; ++closing) close(closing);
    /* Memory limits are the native process's: a lowered one reads back. */
    struct rlimit data_limit;
    getrlimit(RLIMIT_DATA, &data_limit);
    struct rlimit lowered = {data_limit.rlim_max == RLIM_INFINITY ? 1UL << 40 : data_limit.rlim_max,
                             data_limit.rlim_max};
    printf("setrlimit-data=%d\n", setrlimit(RLIMIT_DATA, &lowered));
    struct rlimit data_after;
    getrlimit(RLIMIT_DATA, &data_after);
    printf("getrlimit-data-same=%d\n", data_after.rlim_cur == lowered.rlim_cur);
    int in = (int)syscall(SYS_inotify_init);
    int watch = inotify_add_watch(in, "/", IN_CREATE);
    printf("inotify=%d watch=%d rm=%d\n", in >= 0, watch >= 0, inotify_rm_watch(in, watch));
    close(in);
    return 0;
}
