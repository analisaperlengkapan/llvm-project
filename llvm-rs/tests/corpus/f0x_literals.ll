; No ppc_fp128 signaling NaN with a payload: C++ prints it as `+snan(0x1)`
; and then fails an assertion reading that back (divergence D-0012).
@float_bits = global float f0x2F800000
@double_bits = global double f0x7FEFFFFFFFFFFFFF
@half_bits = global half f0x01e3
@bfloat_bits = global bfloat f0x3F80
@x86_bits = global x86_fp80 f0x0000ffff000000000000
@fp128_nan = global fp128 f0x7fff80000000000000000000deadbeef
@ppc_inf = global ppc_fp128 f0x00000000000000007ff0000000000000
@ppc_bits = global ppc_fp128 f0x0ffff000010000007ff8000000000001
@ppc_nan_payload = global ppc_fp128 f0x00000000000000007ff8000000000001
