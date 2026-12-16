CC = xcrun clang
AR = xcrun ar
CFLAGS ?= -O2 -g
FLAGS = -std=c11 -Wall -Wextra -Werror
FRAMEWORKS = -framework AudioToolbox -framework CoreAudio

.PHONY: all test clean
all: libwasmer_media_coreaudio.a

output.o: output.c output.h
	$(CC) $(CPPFLAGS) $(CFLAGS) $(FLAGS) -c $< -o $@

libwasmer_media_coreaudio.a: output.o
	$(AR) rcs $@ $^

test_output: test_output.c libwasmer_media_coreaudio.a
	$(CC) $(CPPFLAGS) $(CFLAGS) $(FLAGS) $^ $(FRAMEWORKS) -o $@

test: test_output
	./test_output

clean:
	rm -rf output.o libwasmer_media_coreaudio.a test_output test_output.dSYM
