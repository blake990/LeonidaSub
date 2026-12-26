#include <stddef.h>
#include <stdint.h>
#include <string.h>

#if defined(_MSC_VER)
#include <excpt.h>

int leonida_seh_read(const void* src, void* dst, size_t len) {
    __try {
        memcpy(dst, src, len);
        return 1;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return 0;
    }
}

int leonida_seh_call_ptr1(void* fn, void* a0, void** out) {
    typedef void* (*FnPtr1)(void*);
    __try {
        FnPtr1 f = (FnPtr1)fn;
        *out = f(a0);
        return 1;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out = NULL;
        return 0;
    }
}

int leonida_seh_call_u32_ptr(void* fn, uint32_t a0, void** out) {
    typedef void* (*FnU32Ptr)(uint32_t);
    __try {
        FnU32Ptr f = (FnU32Ptr)fn;
        *out = f(a0);
        return 1;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out = NULL;
        return 0;
    }
}

int leonida_seh_call_bone_pos(void* fn, void* skel, void* out_vec4, uint32_t bone_idx) {
    typedef void (*FnBonePos)(void*, void*, uint32_t);
    __try {
        FnBonePos f = (FnBonePos)fn;
        f(skel, out_vec4, bone_idx);
        return 1;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return 0;
    }
}

int leonida_seh_call_ptr_i32(void* fn, void* a0, int32_t* out) {
    typedef int32_t (*FnPtrI32)(void*);
    __try {
        FnPtrI32 f = (FnPtrI32)fn;
        *out = f(a0);
        return 1;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out = 0;
        return 0;
    }
}
#endif
