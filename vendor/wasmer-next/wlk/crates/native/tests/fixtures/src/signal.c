#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <unistd.h>

static volatile sig_atomic_t usr1;
static volatile pid_t usr2_tid;

static void on_usr1(int sig) { usr1 = sig; }
static void on_usr2(int sig) { (void)sig; usr2_tid = gettid(); }

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t done = PTHREAD_COND_INITIALIZER;
static pid_t worker_tid;

static void *worker(void *arg) {
    (void)arg;
    pthread_mutex_lock(&lock);
    worker_tid = gettid();
    pthread_cond_signal(&done);
    while (!usr2_tid) {
        pthread_mutex_unlock(&lock);
        usleep(1000);
        pthread_mutex_lock(&lock);
    }
    pthread_mutex_unlock(&lock);
    return NULL;
}

int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "abort") == 0) {
        abort();
    }
    signal(SIGUSR1, on_usr1);
    signal(SIGUSR2, on_usr2);

    int rc = raise(SIGUSR1);
    printf("raise=%d handled=%d\n", rc, usr1 == SIGUSR1);
    usr1 = 0;
    rc = kill(getpid(), SIGUSR1);
    printf("kill-self=%d handled=%d\n", rc, usr1 == SIGUSR1);
    printf("kill-probe=%d\n", kill(getpid(), 0));
    errno = 0;
    rc = kill(99999, 0);
    printf("kill-missing=%d %s\n", rc, errno == ESRCH ? "ESRCH" : "other");
    errno = 0;
    rc = (int)syscall(SYS_tgkill, getpid(), gettid(), 200);
    printf("tgkill-badsig=%d %s\n", rc, errno == EINVAL ? "EINVAL" : "other");
    usr1 = 0;
    rc = kill(0, SIGUSR1);
    printf("kill-group=%d handled=%d\n", rc, usr1 == SIGUSR1);

    pthread_t thread;
    pthread_mutex_lock(&lock);
    pthread_create(&thread, NULL, worker, NULL);
    while (!worker_tid) pthread_cond_wait(&done, &lock);
    pthread_mutex_unlock(&lock);
    rc = pthread_kill(thread, SIGUSR2);
    pthread_join(thread, NULL);
    printf("pthread-kill=%d in-thread=%d\n", rc, usr2_tid == worker_tid);

    pid_t child = fork();
    if (child == 0) {
        pause();
        _exit(0);
    }
    usleep(20000);
    printf("kill-child=%d\n", kill(child, SIGTERM));
    int status = 0;
    waitpid(child, &status, 0);
    printf("child-status=%d\n", status);

    /* An exited child stays signalable (kill succeeds) until it is reaped. */
    child = fork();
    if (child == 0) _exit(0);
    usleep(50000);
    errno = 0;
    rc = kill(child, 0);
    printf("kill-zombie=%d errno=%d\n", rc, errno);
    waitpid(child, NULL, 0);
    rc = kill(child, 0);
    printf("kill-reaped=%d %s\n", rc, errno == ESRCH ? "ESRCH" : "other");
    fflush(stdout);
    return 0;
}
