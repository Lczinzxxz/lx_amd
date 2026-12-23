/* Keep the host COM call and the exception handler within one C frame. */
#define COBJMACROS
#include <windows.h>
#include <d3d12.h>
#include <stdint.h>

enum { PSO_GRAPHICS = 0, PSO_COMPUTE = 1, PSO_STREAM = 2 };

#if defined(_MSC_VER)
static LONG pso_exception(EXCEPTION_POINTERS *info, uint32_t *fault) {
    const EXCEPTION_RECORD *record = info->ExceptionRecord;
    if ((record->ExceptionFlags & EXCEPTION_NONCONTINUABLE) != 0) {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    switch (record->ExceptionCode) {
    case EXCEPTION_ACCESS_VIOLATION:
    case EXCEPTION_IN_PAGE_ERROR:
    case EXCEPTION_ILLEGAL_INSTRUCTION:
    case EXCEPTION_PRIV_INSTRUCTION:
    case EXCEPTION_INT_DIVIDE_BY_ZERO:
    case EXCEPTION_ARRAY_BOUNDS_EXCEEDED:
    case EXCEPTION_DATATYPE_MISALIGNMENT:
        *fault = record->ExceptionCode;
        return EXCEPTION_EXECUTE_HANDLER;
    default:
        return EXCEPTION_CONTINUE_SEARCH;
    }
}
#endif

HRESULT larp_create_pso_guarded(
    void *device, uint32_t kind, const void *desc,
    const GUID *iid, void **state, uint32_t *fault
) {
    *fault = 0;
    *state = NULL;
#if defined(_MSC_VER)
    __try {
#endif
        switch (kind) {
        case PSO_GRAPHICS:
            return ID3D12Device_CreateGraphicsPipelineState(
                (ID3D12Device *)device, (const D3D12_GRAPHICS_PIPELINE_STATE_DESC *)desc, iid, state);
        case PSO_COMPUTE:
            return ID3D12Device_CreateComputePipelineState(
                (ID3D12Device *)device, (const D3D12_COMPUTE_PIPELINE_STATE_DESC *)desc, iid, state);
        case PSO_STREAM:
            return ID3D12Device2_CreatePipelineState(
                (ID3D12Device2 *)device, (const D3D12_PIPELINE_STATE_STREAM_DESC *)desc, iid, state);
        default:
            return E_INVALIDARG;
        }
#if defined(_MSC_VER)
    } __except (pso_exception(GetExceptionInformation(), fault)) {
        return E_FAIL;
    }
#endif
}

#if defined(_MSC_VER)
uint32_t larp_test_pso_guard(void) {
    uint32_t fault = 0;
    __try {
        RaiseException(EXCEPTION_ILLEGAL_INSTRUCTION, 0, 0, NULL);
    } __except (pso_exception(GetExceptionInformation(), &fault)) {
        return fault;
    }
    return 0;
}
#endif
