/*
 * Oracle-only CLI wrapper for the installed C++ LLVM core.
 *
 * `tests/cpp-core-bench.c` measures in-process work but does not write files.
 * This wrapper provides the `llvm-as`/`llvm-dis` file interface expected by
 * tests/bench.py without requiring LLVM development headers or tools.
 *
 * Build with tests/cpp-cli-wrappers.sh.
 */

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef int LLVMBool;
typedef struct LLVMOpaqueContext *LLVMContextRef;
typedef struct LLVMOpaqueModule *LLVMModuleRef;
typedef struct LLVMOpaqueMemoryBuffer *LLVMMemoryBufferRef;

extern LLVMContextRef LLVMContextCreate(void);
extern void LLVMContextDispose(LLVMContextRef);
extern LLVMMemoryBufferRef LLVMCreateMemoryBufferWithMemoryRangeCopy(const char *, size_t, const char *);
extern LLVMBool LLVMParseIRInContext(LLVMContextRef, LLVMMemoryBufferRef, LLVMModuleRef *, char **);
extern LLVMBool LLVMParseBitcodeInContext2(LLVMContextRef, LLVMMemoryBufferRef, LLVMModuleRef *);
extern LLVMMemoryBufferRef LLVMWriteBitcodeToMemoryBuffer(LLVMModuleRef);
extern LLVMBool LLVMVerifyModule(LLVMModuleRef, int, char **);
extern const char *LLVMGetBufferStart(LLVMMemoryBufferRef);
extern size_t LLVMGetBufferSize(LLVMMemoryBufferRef);
extern void LLVMDisposeMemoryBuffer(LLVMMemoryBufferRef);
extern char *LLVMPrintModuleToString(LLVMModuleRef);
extern void LLVMDisposeModule(LLVMModuleRef);
extern void LLVMDisposeMessage(char *);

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

static void write_file(const char *path, const char *data, size_t length) {
    FILE *file = fopen(path, "wb");
    if (!file) {
        perror(path);
        exit(1);
    }
    if (fwrite(data, 1, length, file) != length) {
        perror(path);
        exit(1);
    }
    fclose(file);
}

int main(int argc, char **argv) {
    if (argc != 4) {
        fprintf(stderr, "usage: %s <as|dis> <input> <output>\n", argv[0]);
        return 2;
    }
    size_t input_length;
    char *input_data = read_file(argv[2], &input_length);
    LLVMContextRef context = LLVMContextCreate();
    LLVMMemoryBufferRef input =
        LLVMCreateMemoryBufferWithMemoryRangeCopy(input_data, input_length, "input");
    LLVMModuleRef module = NULL;
    char *message = NULL;

    if (strcmp(argv[1], "as") == 0) {
        if (LLVMParseIRInContext(context, input, &module, &message)) {
            fprintf(stderr, "parse IR: %s\n", message ? message : "unknown error");
            LLVMDisposeMessage(message);
            return 1;
        }
        /* llvm-as verifies before writing; keep the oracle on equal footing. */
        if (LLVMVerifyModule(module, 2, &message)) {
            fprintf(stderr, "verify IR: %s\n", message ? message : "unknown error");
            LLVMDisposeMessage(message);
            return 1;
        }
        LLVMMemoryBufferRef output = LLVMWriteBitcodeToMemoryBuffer(module);
        if (!output) {
            fprintf(stderr, "write bitcode failed\n");
            return 1;
        }
        write_file(argv[3], LLVMGetBufferStart(output), LLVMGetBufferSize(output));
        LLVMDisposeMemoryBuffer(output);
    } else if (strcmp(argv[1], "dis") == 0) {
        if (LLVMParseBitcodeInContext2(context, input, &module)) {
            fprintf(stderr, "parse bitcode failed\n");
            return 1;
        }
        char *text = LLVMPrintModuleToString(module);
        if (!text) {
            fprintf(stderr, "print module failed\n");
            return 1;
        }
        write_file(argv[3], text, strlen(text));
        LLVMDisposeMessage(text);
    } else {
        fprintf(stderr, "unknown mode: %s\n", argv[1]);
        return 2;
    }

    LLVMDisposeModule(module);
    LLVMContextDispose(context);
    free(input_data);
    return 0;
}
