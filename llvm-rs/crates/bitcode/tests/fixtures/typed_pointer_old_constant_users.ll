; ModuleID = 'typed_pointer_old_constant_users.bc'
source_filename = "typed_pointer_old_constant_users.bc"

@0 = external global i8

define void @1() {
  %constexpr = mul i32 1, 2
  %constexpr1 = inttoptr i32 %constexpr to ptr
  %constexpr2 = or i32 1, 2
  store i32 %constexpr2, ptr %constexpr1, align 4
  ret void
}

define i32 @2() {
  %constexpr = mul i32 1, 2
  %constexpr1 = or i32 1, 2
  %constexpr2 = icmp slt i32 1, 2
  %1 = select i1 %constexpr2, i32 %constexpr, i32 %constexpr1
  ret i32 %1
}

define void @3() {
  %constexpr = mul i32 1, 2
  %constexpr1 = or i32 1, 2
  %1 = call i32 (...) @4(i32 3) [ "deopt"(i32 %constexpr, i32 %constexpr1) ]
  ret void
}

declare i32 @4(...)
