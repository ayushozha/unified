// A nonblocking writev reports how many stream bytes fit in the socket buffer.
//#ExpectedStdout: ok
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <unistd.h>

#define CHECK(c)                                                                     \
	do {                                                                         \
		if (!(c)) {                                                          \
			printf("FAIL %s:%d: %s (errno=%d %s)\n", __FILE__, __LINE__, \
			       #c, errno, strerror(errno));                          \
			exit(1);                                                     \
		}                                                                    \
	} while (0)

static char tail[256 * 1024];
static char received[sizeof tail + 5];

int main(void)
{
	int listener = socket(AF_INET, SOCK_STREAM, 0);
	int client = socket(AF_INET, SOCK_STREAM, 0);
	CHECK(listener >= 0 && client >= 0);

	struct sockaddr_in addr = { .sin_family = AF_INET };
	addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	CHECK(bind(listener, (struct sockaddr *)&addr, sizeof addr) == 0);
	CHECK(listen(listener, 1) == 0);
	socklen_t len = sizeof addr;
	CHECK(getsockname(listener, (struct sockaddr *)&addr, &len) == 0);

	CHECK(connect(client, (struct sockaddr *)&addr, sizeof addr) == 0);
	int server = accept(listener, NULL, NULL);
	CHECK(server >= 0);
	CHECK(fcntl(client, F_SETFL, O_NONBLOCK) == 0);

	memset(tail, 'x', sizeof tail);
	struct iovec iov[] = {
		{ .iov_base = "hello", .iov_len = 5 },
		{ .iov_base = tail, .iov_len = sizeof tail },
	};
	// Leave the peer unread until the write returns.
	ssize_t written = writev(client, iov, 2);
	CHECK(written > 5 && (size_t)written < sizeof received);
	CHECK(recv(server, received, written, MSG_WAITALL | MSG_DONTWAIT) == written);
	CHECK(memcmp(received, "hello", 5) == 0);
	CHECK(memcmp(received + 5, tail, written - 5) == 0);
	CHECK(recv(server, received, 1, MSG_DONTWAIT) == -1 && errno == EAGAIN);

	close(client);
	close(server);
	close(listener);
	puts("ok");
	return 0;
}
