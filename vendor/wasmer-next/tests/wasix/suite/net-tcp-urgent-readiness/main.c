// Regression coverage for https://github.com/wasmerio/wasmer/pull/6861.
//#ExpectedStdout: urgent readiness and peek ok
//#ExpectedStdout: large urgent send ok
//#ExpectedStdout: inline urgent read ok
//#ExpectedStdout: queued data after FIN ok
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/ioctl.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <unistd.h>

#define CHECK(c)                                                                     \
	do {                                                                         \
		if (!(c)) {                                                          \
			printf("FAIL %s:%d: %s (errno=%d %s)\n", __FILE__, __LINE__, \
			       #c, errno, strerror(errno));                          \
			exit(1);                                                     \
		}                                                                    \
	} while (0)

static void tcp_pair(int *sender, int *receiver)
{
	int listener = socket(AF_INET, SOCK_STREAM, 0);
	CHECK(listener >= 0);
	struct sockaddr_in addr = { .sin_family = AF_INET };
	addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	CHECK(bind(listener, (struct sockaddr *)&addr, sizeof addr) == 0);
	socklen_t len = sizeof addr;
	CHECK(getsockname(listener, (struct sockaddr *)&addr, &len) == 0);
	CHECK(listen(listener, 1) == 0);
	*sender = socket(AF_INET, SOCK_STREAM, 0);
	CHECK(*sender >= 0);
	CHECK(connect(*sender, (struct sockaddr *)&addr, sizeof addr) == 0);
	*receiver = accept(listener, NULL, NULL);
	CHECK(*receiver >= 0);
	close(listener);
}

static int select_except(int fd, int seconds)
{
	CHECK(fd < FD_SETSIZE);
	fd_set except;
	FD_ZERO(&except);
	FD_SET(fd, &except);
	struct timeval timeout = { .tv_sec = seconds };
	int n = select(fd + 1, NULL, NULL, &except, &timeout);
	CHECK(n >= 0 && n == FD_ISSET(fd, &except));
	return n;
}

static int queued(int fd)
{
	int bytes = -1;
	CHECK(ioctl(fd, FIONREAD, &bytes) == 0);
	return bytes;
}

static void urgent_readiness(void)
{
	int sender, receiver;
	tcp_pair(&sender, &receiver);
	int ep = epoll_create1(0);
	CHECK(ep >= 0);
	struct epoll_event ev = { .events = EPOLLPRI, .data.fd = receiver };
	CHECK(epoll_ctl(ep, EPOLL_CTL_ADD, receiver, &ev) == 0);

	// Ordinary data must not satisfy any of the three priority interests.
	CHECK(send(sender, "ab", 2, 0) == 2);
	struct pollfd read_ready = { .fd = receiver, .events = POLLIN };
	CHECK(poll(&read_ready, 1, 1000) == 1 && read_ready.revents == POLLIN);
	struct pollfd priority = { .fd = receiver, .events = POLLPRI };
	CHECK(select_except(receiver, 0) == 0);
	CHECK(poll(&priority, 1, 0) == 0);
	CHECK(epoll_wait(ep, &ev, 1, 0) == 0);

	CHECK(send(sender, "U", 1, MSG_OOB) == 1);
	CHECK(send(sender, "cd", 2, 0) == 2);
	CHECK(select_except(receiver, 1) == 1);
	CHECK(poll(&priority, 1, 1000) == 1 && priority.revents == POLLPRI);
	CHECK(epoll_wait(ep, &ev, 1, 1000) == 1 &&
	      ev.events == EPOLLPRI && ev.data.fd == receiver);

	for (int i = 0; i < 3; ++i) {
		CHECK(poll(&read_ready, 1, 0) == 1 && read_ready.revents == POLLIN);
		CHECK(queued(receiver) == 2 && sockatmark(receiver) == 0);
	}
	char buf[8];
	CHECK(recv(receiver, buf, sizeof buf, 0) == 2 && memcmp(buf, "ab", 2) == 0);
	CHECK(sockatmark(receiver) == 1 && queued(receiver) == 0);
	// Probing read readiness at the mark must leave the urgent byte and mark in place.
	for (int i = 0; i < 3; ++i) {
		CHECK(poll(&read_ready, 1, 1000) == 1 && read_ready.revents == POLLIN);
		CHECK(sockatmark(receiver) == 1 && queued(receiver) == 0);
	}
	for (int i = 0; i < 2; ++i) {
		CHECK(recv(receiver, buf, sizeof buf, MSG_OOB | MSG_PEEK) == 1 && buf[0] == 'U');
	}
	CHECK(poll(&priority, 1, 0) == 1 && priority.revents == POLLPRI);
	CHECK(recv(receiver, buf, sizeof buf, MSG_OOB) == 1 && buf[0] == 'U');
	CHECK(recv(receiver, buf, sizeof buf, MSG_OOB) == -1 && errno == EINVAL);
	CHECK(select_except(receiver, 0) == 0);
	CHECK(poll(&priority, 1, 0) == 0);
	CHECK(epoll_wait(ep, &ev, 1, 0) == 0);
	CHECK(recv(receiver, buf, sizeof buf, 0) == 2 && memcmp(buf, "cd", 2) == 0);
	CHECK(sockatmark(receiver) == 0);

	// An urgent byte alone must never look like EOF to a read-readiness probe.
	CHECK(send(sender, "X", 1, MSG_OOB) == 1);
	CHECK(poll(&priority, 1, 1000) == 1 && priority.revents == POLLPRI);
	CHECK(poll(&read_ready, 1, 0) >= 0);
	CHECK(!(read_ready.revents & (POLLHUP | POLLERR)));
	CHECK(sockatmark(receiver) == 1 && queued(receiver) == 0);
	CHECK(recv(receiver, buf, sizeof buf, MSG_OOB) == 1 && buf[0] == 'X');
	CHECK(send(sender, "z", 1, 0) == 1);
	CHECK(read(receiver, buf, sizeof buf) == 1 && buf[0] == 'z');

	close(ep);
	close(receiver);
	close(sender);
	puts("urgent readiness and peek ok");
}

static void large_urgent_send(void)
{
	int sender, receiver;
	tcp_pair(&sender, &receiver);
	char payload[65536];
	memset(payload, 'L', sizeof payload);
	// Sending more than 65527 bytes must not fail with the old datagram size limit.
	CHECK(send(sender, payload, sizeof payload, MSG_OOB | MSG_DONTWAIT) > 0);
	struct pollfd priority = { .fd = receiver, .events = POLLPRI };
	CHECK(poll(&priority, 1, 1000) == 1 && priority.revents == POLLPRI);
	char urgent;
	CHECK(recv(receiver, &urgent, 1, MSG_OOB) == 1 && urgent == 'L');
	close(receiver);
	close(sender);
	puts("large urgent send ok");
}

static void inline_read(void)
{
	int sender, receiver;
	tcp_pair(&sender, &receiver);
	int enabled = 1;
	CHECK(setsockopt(receiver, SOL_SOCKET, SO_OOBINLINE, &enabled, sizeof enabled) == 0);
	CHECK(send(sender, "aU", 2, MSG_OOB) == 2);
	CHECK(send(sender, "b", 1, 0) == 1);
	struct pollfd priority = { .fd = receiver, .events = POLLPRI };
	CHECK(poll(&priority, 1, 1000) == 1 && priority.revents == POLLPRI);
	char buf[8];
	CHECK(recv(receiver, buf, sizeof buf, MSG_OOB) == -1 && errno == EINVAL);
	CHECK(read(receiver, buf, sizeof buf) == 1 && buf[0] == 'a');
	CHECK(sockatmark(receiver) == 1);
	CHECK(read(receiver, buf, 1) == 1 && buf[0] == 'U');
	CHECK(read(receiver, buf, 1) == 1 && buf[0] == 'b');
	close(receiver);
	close(sender);
	puts("inline urgent read ok");
}

static void queued_fin(void)
{
	for (int half_closed = 0; half_closed < 2; ++half_closed) {
		int peer, receiver;
		tcp_pair(&peer, &receiver);
		int ep = epoll_create1(0);
		CHECK(ep >= 0);
		struct epoll_event ev = { .events = EPOLLRDHUP, .data.fd = receiver };
		CHECK(epoll_ctl(ep, EPOLL_CTL_ADD, receiver, &ev) == 0);
		char buf[8];
		if (half_closed) {
			CHECK(write(receiver, "Q", 1) == 1);
			CHECK(shutdown(receiver, SHUT_WR) == 0);
			CHECK(read(peer, buf, sizeof buf) == 1 && buf[0] == 'Q');
			CHECK(read(peer, buf, sizeof buf) == 0);
		}
		CHECK(write(peer, "reply", 5) == 5);
		CHECK(shutdown(peer, SHUT_WR) == 0);
		// Observe FIN first so the data assertions cannot race its arrival.
		CHECK(epoll_wait(ep, &ev, 1, 1000) == 1 && (ev.events & EPOLLRDHUP));
		struct pollfd priority = { .fd = receiver, .events = POLLPRI };
		CHECK(poll(&priority, 1, 0) == half_closed);
		CHECK(priority.revents == (half_closed ? POLLHUP : 0));
		struct pollfd ready = { .fd = receiver, .events = POLLIN };
		for (int i = 0; i < 3; ++i) {
			CHECK(poll(&ready, 1, 0) == 1 && (ready.revents & POLLIN));
			CHECK(queued(receiver) == 5);
		}
		CHECK(read(receiver, buf, 2) == 2 && memcmp(buf, "re", 2) == 0);
		CHECK(poll(&ready, 1, 0) == 1 && (ready.revents & POLLIN));
		CHECK(queued(receiver) == 3);
		CHECK(read(receiver, buf, sizeof buf) == 3 && memcmp(buf, "ply", 3) == 0);
		CHECK(read(receiver, buf, sizeof buf) == 0);
		if (!half_closed) {
			CHECK(write(receiver, "A", 1) == 1);
			CHECK(read(peer, buf, sizeof buf) == 1 && buf[0] == 'A');
		}
		close(ep);
		close(receiver);
		close(peer);
	}
	puts("queued data after FIN ok");
}

int main(void)
{
	urgent_readiness();
	large_urgent_send();
	inline_read();
	queued_fin();
	return 0;
}
