#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <unistd.h>

static long registration = -EOPNOTSUPP;
long __wrap___wasixv2_ext_signal_callback_register(unsigned callback, unsigned flags)
{
    (void)callback;
    assert(flags == 0);
    return registration;
}

extern void __wasm_signal_init(void);
static void handler(int sig) { (void)sig; }

int main(void)
{
    int pipefd[2];
    assert(pipe2(pipefd, O_NONBLOCK) == 0);
    assert(dup2(pipefd[1], 2) == 2);
    close(pipefd[1]);
    const long results[] = { -EOPNOTSUPP, -ENOSYS, -EINVAL, 0 };
    for (unsigned i = 0; i < sizeof results / sizeof *results; ++i) {
        registration = results[i];
        __wasm_signal_init();
        struct sigaction action = { .sa_handler = SIG_DFL };
        assert(sigaction(SIGUSR1, &action, 0) == 0);
        action.sa_handler = SIG_IGN;
        assert(sigaction(SIGUSR1, &action, 0) == 0);
        assert(sigaction(SIGUSR1, 0, &action) == 0);
        char bytes[256];
        assert(read(pipefd[0], bytes, sizeof bytes) == -1 && errno == EAGAIN);
        action.sa_handler = handler;
        errno = EDOM;
        assert(sigaction(SIGUSR1, &action, 0) == 0);
        assert(errno == EDOM);
        assert(sigaction(SIGUSR2, &action, 0) == 0);
        int n = read(pipefd[0], bytes, sizeof bytes);
        if (registration == 0) {
            assert(n == -1 && errno == EAGAIN);
        } else {
            assert(n > 0);
            unsigned lines = 0;
            for (int j = 0; j < n; ++j) lines += bytes[j] == '\n';
            assert(lines == 1);
            assert(read(pipefd[0], bytes, sizeof bytes) == -1 && errno == EAGAIN);
        }
    }
    close(pipefd[0]);
    return 0;
}
