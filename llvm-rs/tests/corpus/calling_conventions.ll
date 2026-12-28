; Functions that the rules for each calling convention accept.

%t = type { i32 }

declare x86_intrcc void @interrupt(ptr byval(%t))
declare x86_intrcc void @interrupt_error(ptr byval(%t), i64)
declare amdgpu_kernel void @kernel(ptr addrspace(4) byref(%t))
declare amdgpu_cs void @shader(i32)
declare amdgpu_gfx_whole_wave i32 @whole_wave(i1, i32)
declare ptx_kernel void @ptx(ptr byval(%t))
declare spir_kernel void @spir(ptr byval(%t))
declare fastcc void @fast(i32)
