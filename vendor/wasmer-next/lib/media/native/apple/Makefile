CC = xcrun clang
AR = xcrun ar
CFLAGS ?= -O2 -g
APPLE_FLAGS = -fobjc-arc -Wall -Wextra -Werror
FRAMEWORKS = -framework Foundation -framework CoreFoundation -framework CoreVideo -framework CoreMedia -framework IOSurface -framework Metal -framework VideoToolbox -framework AudioToolbox

.PHONY: all test clean
all: libwasmer_media_apple.a

media_apple.o: media_apple.m media_apple.h bitstream.h
	$(CC) $(CPPFLAGS) $(CFLAGS) $(APPLE_FLAGS) -c $< -o $@

audio_apple.o: audio_apple.c media_apple.h
	$(CC) $(CPPFLAGS) $(CFLAGS) -Wall -Wextra -Werror -c $< -o $@

libwasmer_media_apple.a: media_apple.o audio_apple.o
	$(AR) rcs $@ $^

test_media_apple: test_media_apple.m libwasmer_media_apple.a
	$(CC) $(CPPFLAGS) $(CFLAGS) $(APPLE_FLAGS) $^ $(FRAMEWORKS) -o $@

test: test_media_apple
	./test_media_apple

clean:
	rm -f media_apple.o audio_apple.o libwasmer_media_apple.a test_media_apple
