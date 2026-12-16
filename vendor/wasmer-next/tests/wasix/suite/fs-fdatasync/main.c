// File synchronization succeeds on a mapped regular file and fails with EINVAL on pipes.
//#MappedDirectory: .:/data
//#ExpectedFile: sync-test:ab
//#ExpectedStdout: PASS
#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>

int main(void)
{
	int fd = open("/data/sync-test", O_CREAT | O_TRUNC | O_WRONLY, 0600);
	if (fd < 0 || write(fd, "a", 1) != 1 || fdatasync(fd) != 0 ||
	    write(fd, "b", 1) != 1 || fsync(fd) != 0 || close(fd) != 0) {
		perror("sync-test");
		return 1;
	}

	int fds[2];
	if (pipe(fds) < 0) {
		perror("pipe");
		return 1;
	}
	for (int i = 0; i < 2; i++) {
		errno = 0;
		if (fdatasync(fds[i]) != -1 || errno != EINVAL) {
			fprintf(stderr, "fdatasync on pipe end %d: expected EINVAL, got errno %d\n", i, errno);
			return 1;
		}
		errno = 0;
		if (fsync(fds[i]) != -1 || errno != EINVAL) {
			fprintf(stderr, "fsync on pipe end %d: expected EINVAL, got errno %d\n", i, errno);
			return 1;
		}
		close(fds[i]);
	}

	puts("PASS");
	return 0;
}
