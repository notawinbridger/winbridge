// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * Userspace unit tests for wb_pe.h. Build and run with `make test`.
 *
 * Every buffer handed to the classifier is a heap copy of exactly the
 * stated length, so AddressSanitizer flags any read past it.
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include "wb_pe.h"

#define BPRM_BUF_SIZE 256 /* BINPRM_BUF_SIZE, include/uapi/linux/binfmts.h */

static int failures, checks;

static const char *kind_name(enum wb_kind k)
{
	switch (k) {
	case WB_NONE: return "NONE";
	case WB_EXE: return "EXE";
	case WB_DLL: return "DLL";
	case WB_MSI: return "MSI";
	}
	return "?";
}

#define EXPECT(what, got, want) do {					\
	enum wb_kind g_ = (got), w_ = (want);				\
	checks++;							\
	if (g_ != w_) {							\
		failures++;						\
		fprintf(stderr, "FAIL %s:%d %s: got %s want %s\n",	\
			__FILE__, __LINE__, (what), kind_name(g_),	\
			kind_name(w_));					\
	}								\
} while (0)

static unsigned char *dup_exact(const unsigned char *p, size_t n)
{
	unsigned char *q = malloc(n ? n : 1);

	if (!q) {
		perror("malloc");
		exit(2);
	}
	if (n)
		memcpy(q, p, n);
	return q;
}

static enum wb_kind classify_buf(const unsigned char *p, size_t n,
				 const char *path)
{
	unsigned char *q = dup_exact(p, n);
	enum wb_kind k = wb_classify(q, n, path);

	free(q);
	return k;
}

/* Mirrors load_winbridge(): 256-byte head, then a read of the NT headers. */
static enum wb_kind classify_fd(int fd, const char *path)
{
	unsigned char head[BPRM_BUF_SIZE], nt[WB_NT_HDR_SIZE], *q;
	enum wb_kind k;
	struct stat st;
	size_t len, need;
	ssize_t n;

	if (fstat(fd, &st) < 0)
		return WB_NONE;
	len = st.st_size < (off_t)sizeof(head) ? (size_t)st.st_size : sizeof(head);
	if (pread(fd, head, len, 0) != (ssize_t)len)
		return WB_NONE;
	q = dup_exact(head, len);
	need = wb_pe_need(q, len);
	if (need > len && (off_t)need <= st.st_size) {
		n = pread(fd, nt, sizeof(nt), (off_t)(need - WB_NT_HDR_SIZE));
		if (n > 0) {
			unsigned char *r = dup_exact(nt, (size_t)n);

			k = wb_classify_nt(r, (size_t)n);
			free(r);
		} else {
			k = WB_NONE;
		}
	} else {
		k = wb_classify(q, len, path);
	}
	free(q);
	return k;
}

static enum wb_kind classify_path(const char *path)
{
	int fd = open(path, O_RDONLY | O_CLOEXEC);
	enum wb_kind k;

	if (fd < 0)
		return (enum wb_kind)-1;
	k = classify_fd(fd, path);
	close(fd);
	return k;
}

static enum wb_kind classify_via_file(const unsigned char *p, size_t n)
{
	FILE *f = tmpfile();
	enum wb_kind k;

	if (!f || fwrite(p, 1, n, f) != n || fflush(f)) {
		perror("tmpfile");
		exit(2);
	}
	k = classify_fd(fileno(f), NULL);
	fclose(f);
	return k;
}

static void put16(unsigned char *p, unsigned v)
{
	p[0] = v & 0xff;
	p[1] = (v >> 8) & 0xff;
}

static void put32(unsigned char *p, unsigned long v)
{
	put16(p, v & 0xffff);
	put16(p + 2, (v >> 16) & 0xffff);
}

/* Minimal valid PE header at @lfanew: AMD64, PE32+, console, not a DLL. */
static void make_pe(unsigned char *b, size_t size, unsigned long lfanew)
{
	unsigned char *nt = b + lfanew;

	memset(b, 0, size);
	b[0] = 'M';
	b[1] = 'Z';
	put32(b + 0x3c, lfanew);
	memcpy(nt, "PE\0\0", 4);
	put16(nt + 4, 0x8664);		/* Machine */
	put16(nt + 6, 1);		/* NumberOfSections */
	put16(nt + 20, 0xf0);		/* SizeOfOptionalHeader */
	put16(nt + 22, 0x0022);		/* EXECUTABLE_IMAGE | LARGE_ADDRESS_AWARE */
	put16(nt + 24, 0x20b);		/* PE32+ */
	put16(nt + 24 + 68, 3);		/* Subsystem: CUI */
}

#define SUBSYS(nt) ((nt) + 24 + 68)

static void test_synthetic(void)
{
	unsigned char b[1024], ole[512];
	unsigned char *nt = b + 0x80;
	static const unsigned char ole_magic[8] = {
		0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1
	};
	static const unsigned efi[] = { 10, 11, 12, 13 };
	static const unsigned bad_machine[] = { 0xaa64, 0x1c4, 0x1c0, 0x200, 0 };
	size_t i;

	make_pe(b, sizeof(b), 0x80);
	EXPECT("valid amd64 cui", classify_buf(b, sizeof(b), NULL), WB_EXE);
	EXPECT("valid, len exactly need", classify_buf(b, 0x80 + WB_NT_HDR_SIZE, NULL), WB_EXE);
	EXPECT("valid via file", classify_via_file(b, sizeof(b)), WB_EXE);
	put16(SUBSYS(nt), 2);
	EXPECT("gui", classify_buf(b, sizeof(b), NULL), WB_EXE);
	put16(nt + 22, 0x2022);
	EXPECT("dll", classify_buf(b, sizeof(b), NULL), WB_DLL);

	make_pe(b, sizeof(b), 0x80);
	put16(nt + 4, 0x14c);
	put16(nt + 24, 0x10b);
	put16(nt + 20, 0xe0);
	EXPECT("i386 pe32", classify_buf(b, sizeof(b), NULL), WB_EXE);

	/* MSI: OLE magic + name */
	memset(ole, 0, sizeof(ole));
	memcpy(ole, ole_magic, sizeof(ole_magic));
	EXPECT("ole .msi", classify_buf(ole, sizeof(ole), "/tmp/setup.msi"), WB_MSI);
	EXPECT("ole .MSI", classify_buf(ole, sizeof(ole), "SETUP.MsI"), WB_MSI);
	EXPECT("ole magic only, len 8", classify_buf(ole, 8, "a.msi"), WB_MSI);
	EXPECT("ole .doc", classify_buf(ole, sizeof(ole), "/tmp/letter.doc"), WB_NONE);
	EXPECT("ole .xls", classify_buf(ole, sizeof(ole), "book.xls"), WB_NONE);
	EXPECT("ole .msix", classify_buf(ole, sizeof(ole), "pkg.msix"), WB_NONE);
	EXPECT("ole msi no dot", classify_buf(ole, sizeof(ole), "setupmsi"), WB_NONE);
	EXPECT("ole null path", classify_buf(ole, sizeof(ole), NULL), WB_NONE);
	EXPECT("ole path .msi alone", classify_buf(ole, sizeof(ole), ".msi"), WB_MSI);
	EXPECT("ole dir/.msi", classify_buf(ole, sizeof(ole), "/tmp/.msi"), WB_MSI);
	EXPECT("ole x.MsI", classify_buf(ole, sizeof(ole), "x.MsI"), WB_MSI);
	EXPECT("ole path msi (3 chars)", classify_buf(ole, sizeof(ole), "msi"), WB_NONE);
	EXPECT("ole path empty", classify_buf(ole, sizeof(ole), ""), WB_NONE);
	EXPECT("ole trailing slash", classify_buf(ole, sizeof(ole), "x.msi/"), WB_NONE);
	EXPECT("ole /dev/fd/3/x.msi", classify_buf(ole, sizeof(ole), "/dev/fd/3/x.msi"), WB_MSI);
	EXPECT("ole truncated magic", classify_buf(ole, 7, "a.msi"), WB_NONE);
	ole[7] = 0;
	EXPECT("ole wrong magic", classify_buf(ole, sizeof(ole), "a.msi"), WB_NONE);
	EXPECT("pe named .msi is still exe", classify_buf(b, sizeof(b), "x.msi"), WB_EXE);

	/* DOS-only MZ: no PE signature */
	make_pe(b, sizeof(b), 0x80);
	memset(nt, 0, 4);
	EXPECT("dos only, zero sig", classify_buf(b, sizeof(b), NULL), WB_NONE);
	put32(b + 0x3c, 0);
	EXPECT("dos only, lfanew 0", classify_buf(b, sizeof(b), NULL), WB_NONE);
	make_pe(b, sizeof(b), 0x80);
	memcpy(nt, "NE\0\0", 4);
	EXPECT("NE", classify_buf(b, sizeof(b), NULL), WB_NONE);
	memcpy(nt, "LE\0\0", 4);
	EXPECT("LE", classify_buf(b, sizeof(b), NULL), WB_NONE);
	memcpy(nt, "PE\0\1", 4);
	EXPECT("PE sig bad tail", classify_buf(b, sizeof(b), NULL), WB_NONE);

	/* e_lfanew bounds */
	make_pe(b, sizeof(b), 0x80);
	put32(b + 0x3c, 0xfffffffcUL);
	EXPECT("lfanew 0xFFFFFFFC", classify_buf(b, sizeof(b), NULL), WB_NONE);
	EXPECT("lfanew 0xFFFFFFFC via file", classify_via_file(b, sizeof(b)), WB_NONE);
	put32(b + 0x3c, 0xffffffffUL);
	EXPECT("lfanew 0xFFFFFFFF", classify_buf(b, sizeof(b), NULL), WB_NONE);
	put32(b + 0x3c, 0x3f);
	EXPECT("lfanew 0x3f", classify_buf(b, sizeof(b), NULL), WB_NONE);
	put32(b + 0x3c, 0x10001);
	EXPECT("lfanew 64K+1", classify_buf(b, sizeof(b), NULL), WB_NONE);
	put32(b + 0x3c, 0x1000);
	EXPECT("lfanew past end", classify_buf(b, sizeof(b), NULL), WB_NONE);
	EXPECT("lfanew past end via file", classify_via_file(b, sizeof(b)), WB_NONE);
	{
		/* Valid header that ends one byte after the 1024 bytes we pass. */
		unsigned char c[sizeof(b) + 1];

		make_pe(c, sizeof(c), sizeof(b) - WB_NT_HDR_SIZE + 1);
		EXPECT("nt header complete", classify_buf(c, sizeof(c), NULL), WB_EXE);
		EXPECT("nt header one byte past end", classify_buf(c, sizeof(b), NULL), WB_NONE);
		EXPECT("nt header one byte past end via file", classify_via_file(c, sizeof(b)), WB_NONE);
		memcpy(b, c, sizeof(b));
	}
	if (wb_pe_need(b, sizeof(b)) != sizeof(b) + 1) {
		failures++;
		fprintf(stderr, "FAIL wb_pe_need off by one\n");
	}
	checks++;

	/* e_lfanew > 256: headers beyond bprm->buf */
	make_pe(b, sizeof(b), 0x300);
	EXPECT("lfanew 0x300 full buffer", classify_buf(b, sizeof(b), NULL), WB_EXE);
	EXPECT("lfanew 0x300 head only", classify_buf(b, BPRM_BUF_SIZE, NULL), WB_NONE);
	EXPECT("lfanew 0x300 via file (kernel path)", classify_via_file(b, sizeof(b)), WB_EXE);
	EXPECT("lfanew 0x300 truncated file", classify_via_file(b, 0x300 + WB_NT_HDR_SIZE - 1), WB_NONE);
	{
		size_t big = 0x10000 + WB_NT_HDR_SIZE;
		unsigned char *p = calloc(1, big);

		make_pe(p, big, 0x10000);
		EXPECT("lfanew 64K exact", classify_buf(p, big, NULL), WB_EXE);
		EXPECT("lfanew 64K via file", classify_via_file(p, big), WB_EXE);
		free(p);
	}

	/* truncated optional header */
	make_pe(b, sizeof(b), 0x80);
	put16(nt + 20, 69);
	EXPECT("SizeOfOptionalHeader 69", classify_buf(b, sizeof(b), NULL), WB_NONE);
	put16(nt + 20, 70);
	EXPECT("SizeOfOptionalHeader 70", classify_buf(b, sizeof(b), NULL), WB_EXE);
	put16(nt + 20, 0);
	EXPECT("SizeOfOptionalHeader 0", classify_buf(b, sizeof(b), NULL), WB_NONE);
	make_pe(b, sizeof(b), 0x80);
	EXPECT("buffer ends inside optional header",
	       classify_buf(b, 0x80 + WB_NT_HDR_SIZE - 1, NULL), WB_NONE);
	EXPECT("file ends inside optional header",
	       classify_via_file(b, 0x80 + WB_NT_HDR_SIZE - 1), WB_NONE);
	put16(nt + 24, 0x107);
	EXPECT("ROM optional magic", classify_buf(b, sizeof(b), NULL), WB_NONE);

	/* machines Wine cannot run here */
	for (i = 0; i < sizeof(bad_machine) / sizeof(bad_machine[0]); i++) {
		make_pe(b, sizeof(b), 0x80);
		put16(nt + 4, bad_machine[i]);
		EXPECT("bad machine", classify_buf(b, sizeof(b), NULL), WB_NONE);
	}

	/* subsystems that are not Windows programs */
	for (i = 0; i < sizeof(efi) / sizeof(efi[0]); i++) {
		make_pe(b, sizeof(b), 0x80);
		put16(SUBSYS(nt), efi[i]);
		EXPECT("efi subsystem", classify_buf(b, sizeof(b), NULL), WB_NONE);
	}
	make_pe(b, sizeof(b), 0x80);
	put16(SUBSYS(nt), 1);
	EXPECT("native subsystem", classify_buf(b, sizeof(b), NULL), WB_NONE);
	put16(SUBSYS(nt), 0);
	EXPECT("unknown subsystem", classify_buf(b, sizeof(b), NULL), WB_NONE);
	put16(SUBSYS(nt), 9);
	EXPECT("wince subsystem", classify_buf(b, sizeof(b), NULL), WB_NONE);

	/* degenerate inputs */
	EXPECT("NULL buf", wb_classify(NULL, 100, "a.msi"), WB_NONE);
	EXPECT("len 0", classify_buf(b, 0, NULL), WB_NONE);
	EXPECT("MZ len 2", classify_buf((const unsigned char *)"MZ", 2, NULL), WB_NONE);
	EXPECT("MZ len 0x3f", classify_buf(b, 0x3f, NULL), WB_NONE);
	EXPECT("nt NULL", wb_classify_nt(NULL, 1000), WB_NONE);
	EXPECT("script", classify_buf((const unsigned char *)"#!/bin/sh\necho MZ\n", 18, NULL), WB_NONE);
	EXPECT("empty file", classify_via_file(b, 0), WB_NONE);
}

/* Random and mutated inputs: must never crash or read out of bounds. */
static void test_fuzz(void)
{
	unsigned char b[1024];
	unsigned seed = 12345;
	int i, j;

	for (i = 0; i < 200000; i++) {
		size_t len;

		make_pe(b, sizeof(b), 0x40 + (i % 0x300));
		for (j = 0; j < 1 + i % 8; j++) {
			seed = seed * 1103515245u + 12345u;
			b[(seed >> 8) % 0x400] = (unsigned char)(seed >> 20);
		}
		seed = seed * 1103515245u + 12345u;
		len = (seed >> 8) % (sizeof(b) + 1);
		(void)classify_buf(b, len, (i & 1) ? "x.msi" : NULL);
		(void)wb_classify_nt(b + (seed >> 4) % 64, (seed >> 12) % 128);
	}
	checks++;
}

static int has_suffix(const char *s, const char *suf)
{
	size_t a = strlen(s), b = strlen(suf);

	return a >= b && strcmp(s + a - b, suf) == 0;
}

/*
 * Wine images whose headers disagree with their file name, checked with
 * `objdump -p`: vga.dll is Subsystem 1 (NT native), ntoskrnl.exe has
 * IMAGE_FILE_DLL set (Characteristics 0x2026 / 0x2106).
 */
static enum wb_kind wine_expect(const char *name, enum wb_kind by_ext)
{
	if (strcmp(name, "vga.dll") == 0)
		return WB_NONE;
	if (strcmp(name, "ntoskrnl.exe") == 0)
		return WB_DLL;
	return by_ext;
}

static void test_wine_dir(const char *dir)
{
	char path[4096];
	struct dirent *de;
	int nexe = 0, ndll = 0;
	DIR *d = opendir(dir);

	if (!d) {
		printf("SKIP %s: %s\n", dir, strerror(errno));
		return;
	}
	while ((de = readdir(d))) {
		enum wb_kind want;

		if (has_suffix(de->d_name, ".exe"))
			want = WB_EXE, nexe++;
		else if (has_suffix(de->d_name, ".dll"))
			want = WB_DLL, ndll++;
		else
			continue;
		want = wine_expect(de->d_name, want);
		snprintf(path, sizeof(path), "%s/%s", dir, de->d_name);
		EXPECT(path, classify_path(path), want);
	}
	closedir(d);
	printf("checked %s: %d exe, %d dll\n", dir, nexe, ndll);
	if (nexe == 0 || ndll == 0) {
		failures++;
		fprintf(stderr, "FAIL %s: expected both exe and dll files\n", dir);
	}
}

static void test_real_files(void)
{
	static const char *const efi[] = {
		"/usr/lib/systemd/boot/efi/systemd-bootx64.efi",
		"/usr/lib/systemd/boot/efi/systemd-bootia32.efi",
		"/usr/share/edk2/x64/Shell.efi",
		"/boot/grub/x86_64-efi/grub.efi",
		NULL
	};
	int i, nefi = 0;

	test_wine_dir("/usr/lib/wine/x86_64-windows");
	test_wine_dir("/usr/lib/wine/i386-windows");

	EXPECT("/bin/sh", classify_path("/bin/sh"), WB_NONE);

	for (i = 0; efi[i]; i++) {
		if (access(efi[i], R_OK) != 0)
			continue;
		EXPECT(efi[i], classify_path(efi[i]), WB_NONE);
		nefi++;
	}
	if (!nefi)
		printf("SKIP real .efi: none readable\n");
	else
		printf("checked %d real .efi file(s)\n", nefi);
}

int main(void)
{
	test_synthetic();
	test_fuzz();
	test_real_files();
	printf("%d checks, %d failures\n", checks, failures);
	return failures ? 1 : 0;
}
