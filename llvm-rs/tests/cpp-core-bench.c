/*
 * Oracle-only in-process benchmark for the C++ LLVM core.
 *
 * This file is not part of the Rust workspace and is never linked into the
 * Rust core. It links the installed libLLVM so parse/print/assemble/read work
 * can be compared without process startup or file I/O.
 *
 * Build (LLVM 19, no development headers required):
 *   cc -O2 -o /tmp/llvm-c-api-bench tests/cpp-core-bench.c \
 *      -L/usr/lib/x86_64-linux-gnu -lLLVM-19 -Wl,-rpath,/usr/lib/x86_64-linux-gnu
 *
 * Run:
 *   /tmp/llvm-c-api-bench <input.ll> <iterations> parse|print|assemble|read
 */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef int LLVMBool;
typedef struct LLVMOpaqueContext *LLVMContextRef;
typedef struct LLVMOpaqueModule *LLVMModuleRef;
typedef struct LLVMOpaqueMemoryBuffer *LLVMMemoryBufferRef;

extern LLVMContextRef LLVMContextCreate(void);
extern void LLVMContextDispose(LLVMContextRef);
extern LLVMMemoryBufferRef LLVMCreateMemoryBufferWithMemoryRangeCopy(const char *, size_t, const char *);
extern void LLVMDisposeMemoryBuffer(LLVMMemoryBufferRef);
extern const char *LLVMGetBufferStart(LLVMMemoryBufferRef);
extern size_t LLVMGetBufferSize(LLVMMemoryBufferRef);
extern LLVMBool LLVMParseIRInContext(LLVMContextRef, LLVMMemoryBufferRef, LLVMModuleRef *, char **);
extern LLVMBool LLVMParseBitcodeInContext2(LLVMContextRef, LLVMMemoryBufferRef, LLVMModuleRef *);
extern LLVMMemoryBufferRef LLVMWriteBitcodeToMemoryBuffer(LLVMModuleRef);
extern char *LLVMPrintModuleToString(LLVMModuleRef);
extern void LLVMDisposeModule(LLVMModuleRef);
extern void LLVMDisposeMessage(char *);

static void die(const char *message, char *detail) {
    fprintf(stderr, "%s: %s\n", message, detail ? detail : "unknown error");
    if (detail) {
        LLVMDisposeMessage(detail);
    }
    exit(1);
}

static char *read_file(const char *path, size_t *length) {
    FILE *file = fopen(path, "rb");
    if (!file) {
        perror(path);
        exit(1);
    }
    fseek(file, 0, SEEK_END);
    long size = ftell(file);
    fseek(file, 0, SEEK_SET);
    char *data = malloc((size_t)size);
    if (!data || fread(data, 1, (size_t)size, file) != (size_t)size) {
        perror(path);
        exit(1);
    }
    fclose(file);
    *length = (size_t)size;
    return data;
}

static double now_ms(void) {
    struct timespec time;
    clock_gettime(CLOCK_MONOTONIC, &time);
    return time.tv_sec * 1000.0 + time.tv_nsec / 1000000.0;
}

int main(int argc, char **argv) {
    if (argc != 4) {
        fprintf(stderr, "usage: %s <input> <iterations> <parse|print|assemble|read>\n", argv[0]);
        return 1;
    }
    size_t source_length;
    char *source = read_file(argv[1], &source_length);
    long iterations = strtol(argv[2], NULL, 10);
    const char *mode = argv[3];
    LLVMContextRef context = LLVMContextCreate();
    char *bitcode = NULL;
    size_t bitcode_length = 0;

    if (strcmp(mode, "read") == 0) {
        LLVMMemoryBufferRef input =
            LLVMCreateMemoryBufferWithMemoryRangeCopy(source, source_length, "input");
        LLVMModuleRef module = NULL;
        char *message = NULL;
        if (LLVMParseIRInContext(context, input, &module, &message)) {
            die("parse IR", message);
        }
        LLVMMemoryBufferRef output = LLVMWriteBitcodeToMemoryBuffer(module);
        if (!output) {
            die("write bitcode", NULL);
        }
        bitcode_length = LLVMGetBufferSize(output);
        bitcode = malloc(bitcode_length);
        memcpy(bitcode, LLVMGetBufferStart(output), bitcode_length);
        LLVMDisposeMemoryBuffer(output);
        LLVMDisposeModule(module);
    }

    volatile size_t sink = 0;
    double start = now_ms();
    for (long i = 0; i < iterations; i++) {
        LLVMMemoryBufferRef input = LLVMCreateMemoryBufferWithMemoryRangeCopy(
            bitcode ? bitcode : source, bitcode ? bitcode_length : source_length, "input");
        LLVMModuleRef module = NULL;
        char *message = NULL;
        if (bitcode) {
            if (LLVMParseBitcodeInContext2(context, input, &module)) {
                die("parse bitcode", NULL);
            }
        } else if (LLVMParseIRInContext(context, input, &module, &message)) {
            die("parse IR", message);
        }
        if (strcmp(mode, "print") == 0) {
            char *text = LLVMPrintModuleToString(module);
            if (!text) {
                die("print module", NULL);
            }
            sink += strlen(text);
            LLVMDisposeMessage(text);
        } else if (strcmp(mode, "assemble") == 0) {
            LLVMMemoryBufferRef output = LLVMWriteBitcodeToMemoryBuffer(module);
            if (!output) {
                die("write bitcode", NULL);
            }
            sink += LLVMGetBufferSize(output);
            LLVMDisposeMemoryBuffer(output);
        }
        LLVMDisposeModule(module);
    }
    double elapsed = now_ms() - start;
    printf("iterations=%ld total_ms=%.3f per_iter_us=%.3f output=%zu\n",
           iterations, elapsed, elapsed * 1000.0 / iterations, (size_t)sink);
    free(bitcode);
    free(source);
    LLVMContextDispose(context);
    return 0;
}
