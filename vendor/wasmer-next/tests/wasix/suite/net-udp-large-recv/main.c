// A large loopback UDP datagram is received as one intact record.
//#ExpectedStdout: ok
#include <arpa/inet.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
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

static unsigned char payload[20480];
static unsigned char received[sizeof payload];

int main(void)
{
	int receiver = socket(AF_INET, SOCK_DGRAM, 0);
	int sender = socket(AF_INET, SOCK_DGRAM, 0);
	CHECK(receiver >= 0 && sender >= 0);

	struct sockaddr_in addr = { .sin_family = AF_INET };
	addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	CHECK(bind(receiver, (struct sockaddr *)&addr, sizeof addr) == 0);
	socklen_t len = sizeof addr;
	CHECK(getsockname(receiver, (struct sockaddr *)&addr, &len) == 0);

	for (size_t i = 0; i < sizeof payload; i++)
		payload[i] = (unsigned char)i;
	CHECK(sendto(sender, payload, sizeof payload, 0, (struct sockaddr *)&addr,
		     sizeof addr) == (ssize_t)sizeof payload);
	// The local send queues the datagram synchronously.
	CHECK(recvfrom(receiver, received, sizeof received, MSG_DONTWAIT, NULL, NULL)
	      == (ssize_t)sizeof payload);
	CHECK(memcmp(payload, received, sizeof payload) == 0);
	CHECK(recvfrom(receiver, received, sizeof received, MSG_DONTWAIT, NULL, NULL) == -1
	      && errno == EAGAIN);

	close(sender);
	close(receiver);
	puts("ok");
	return 0;
}
