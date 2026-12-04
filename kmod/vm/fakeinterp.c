/* Fake WinBridge interpreter for the QEMU harness: report argv, credentials and whether argv[1] is readable, exit 42. */
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv)
{
	int fd;

	printf("argc=%d\n", argc);
	for (int i = 0; i < argc; i++)
		printf("argv[%d]=%s\n", i, argv[i]);
	printf("euid=%u egid=%u uid=%u gid=%u\n", (unsigned)geteuid(), (unsigned)getegid(),
	       (unsigned)getuid(), (unsigned)getgid());
	fd = argc > 1 ? open(argv[1], O_RDONLY) : -1;
	printf("argv1-open=%s\n", fd >= 0 ? "ok" : strerror(errno));
	return 42;
}
