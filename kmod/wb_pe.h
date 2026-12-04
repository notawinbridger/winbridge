/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * wb_pe.h - recognise Windows programs from their header bytes.
 *
 * Pure functions on caller-supplied buffers: no allocation, no I/O, no
 * kernel APIs. The same file builds in the kernel module and in the
 * userspace unit test (test/pe_test.c). Every byte is treated as hostile:
 * all reads are bounds-checked against the length the caller passes.
 *
 * Classification only. Nothing here loads or runs Windows code; that stays
 * in user space (Wine, started by winbridge-exec).
 */
#ifndef WB_PE_H
#define WB_PE_H

#ifdef __KERNEL__
#include <linux/types.h>
#else
#include <stddef.h>
#include <stdint.h>
typedef uint8_t u8;
typedef uint16_t u16;
typedef uint32_t u32;
#endif

enum wb_kind {
	WB_NONE = 0,	/* not ours: let the next binfmt handler try */
	WB_EXE,		/* PE image, Windows GUI/CUI, not a DLL */
	WB_DLL,		/* PE image with IMAGE_FILE_DLL */
	WB_MSI,		/* OLE compound file named *.msi */
};

#define WB_DOS_HDR_SIZE		0x40u	/* IMAGE_DOS_HEADER */
#define WB_LFANEW_OFF		0x3cu
#define WB_LFANEW_MAX		0x10000u	/* 64 KiB, far beyond any real stub */
/* "PE\0\0" + IMAGE_FILE_HEADER (20) + optional header up to Subsystem (70) */
#define WB_NT_HDR_SIZE		(4u + 20u + 70u)

#define WB_MACHINE_I386		0x014cu
#define WB_MACHINE_AMD64	0x8664u
#define WB_FILE_DLL		0x2000u
#define WB_OPT_PE32		0x010bu
#define WB_OPT_PE32PLUS		0x020bu
/* Subsystem sits at offset 68 in both PE32 and PE32+ optional headers. */
#define WB_OPT_SUBSYSTEM_OFF	68u
#define WB_SUBSYS_GUI		2u
#define WB_SUBSYS_CUI		3u

static inline u16 wb_le16(const unsigned char *p)
{
	return (u16)(p[0] | (p[1] << 8));
}

static inline u32 wb_le32(const unsigned char *p)
{
	return (u32)p[0] | ((u32)p[1] << 8) | ((u32)p[2] << 16) |
	       ((u32)p[3] << 24);
}

/*
 * wb_pe_need - bytes from the start of the file needed to classify a PE.
 * @buf: first bytes of the file
 * @len: valid bytes in @buf (never more than the file size)
 *
 * Return: e_lfanew + WB_NT_HDR_SIZE, or 0 if this cannot be a PE (no "MZ",
 * DOS header truncated, or e_lfanew outside [0x40, WB_LFANEW_MAX]). The
 * NT headers then start at (return value - WB_NT_HDR_SIZE). Bounded by
 * WB_LFANEW_MAX + WB_NT_HDR_SIZE, so the addition cannot overflow.
 */
static inline size_t wb_pe_need(const unsigned char *buf, size_t len)
{
	u32 lfanew;

	if (!buf || len < WB_DOS_HDR_SIZE || buf[0] != 'M' || buf[1] != 'Z')
		return 0;
	lfanew = wb_le32(buf + WB_LFANEW_OFF);
	if (lfanew < WB_DOS_HDR_SIZE || lfanew > WB_LFANEW_MAX)
		return 0;
	return (size_t)lfanew + WB_NT_HDR_SIZE;
}

/*
 * wb_classify_nt - classify the NT headers of a PE file.
 * @nt: bytes starting at e_lfanew (the "PE\0\0" signature)
 * @len: valid bytes in @nt
 *
 * Return: WB_EXE, WB_DLL or WB_NONE.
 */
static inline enum wb_kind wb_classify_nt(const unsigned char *nt, size_t len)
{
	const unsigned char *opt;
	u16 machine, opt_size, chars, magic, subsys;

	if (!nt || len < WB_NT_HDR_SIZE)
		return WB_NONE;
	if (nt[0] != 'P' || nt[1] != 'E' || nt[2] != 0 || nt[3] != 0)
		return WB_NONE;

	machine = wb_le16(nt + 4);
	opt_size = wb_le16(nt + 20);
	chars = wb_le16(nt + 22);
	opt = nt + 24;

	/* Wine on this x86_64 host runs only x86 and x86-64 PE images. */
	if (machine != WB_MACHINE_I386 && machine != WB_MACHINE_AMD64)
		return WB_NONE;
	if (opt_size < WB_OPT_SUBSYSTEM_OFF + 2)
		return WB_NONE;
	magic = wb_le16(opt);
	if (magic != WB_OPT_PE32 && magic != WB_OPT_PE32PLUS)
		return WB_NONE;
	/* Native drivers, EFI images and the rest are not Windows programs. */
	subsys = wb_le16(opt + WB_OPT_SUBSYSTEM_OFF);
	if (subsys != WB_SUBSYS_GUI && subsys != WB_SUBSYS_CUI)
		return WB_NONE;

	return (chars & WB_FILE_DLL) ? WB_DLL : WB_EXE;
}

static inline int wb_has_msi_ext(const char *path)
{
	static const char ext[] = ".msi";
	size_t n = 0, i;

	if (!path)
		return 0;
	while (path[n])
		n++;
	if (n < sizeof(ext) - 1)
		return 0;
	path += n - (sizeof(ext) - 1);
	for (i = 0; i < sizeof(ext) - 1; i++) {
		char c = path[i];

		if (c >= 'A' && c <= 'Z')
			c = (char)(c - 'A' + 'a');
		if (c != ext[i])
			return 0;
	}
	return 1;
}

/*
 * wb_classify - classify a file from its first bytes and its path.
 * @buf: bytes from the start of the file
 * @len: valid bytes in @buf (never more than the file size)
 * @path: path of the program, used only for the ".msi" check; may be NULL
 *
 * If wb_pe_need() exceeds @len the PE headers are not in @buf and the
 * result is WB_NONE; callers with more of the file should read the NT
 * headers and call wb_classify_nt() directly.
 */
static inline enum wb_kind wb_classify(const unsigned char *buf, size_t len,
				       const char *path)
{
	static const unsigned char ole[8] = {
		0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1
	};
	size_t need, i;

	if (!buf)
		return WB_NONE;

	/* OLE magic alone also matches .doc/.xls: require the .msi name. */
	if (len >= sizeof(ole)) {
		for (i = 0; i < sizeof(ole) && buf[i] == ole[i]; i++)
			;
		if (i == sizeof(ole))
			return wb_has_msi_ext(path) ? WB_MSI : WB_NONE;
	}

	need = wb_pe_need(buf, len);
	if (!need || need > len)
		return WB_NONE;
	return wb_classify_nt(buf + need - WB_NT_HDR_SIZE, WB_NT_HDR_SIZE);
}

#endif /* WB_PE_H */
