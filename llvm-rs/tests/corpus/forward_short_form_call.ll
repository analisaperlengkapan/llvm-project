; A forward local used as both the callee and an argument of a short-form call.

define void @caller() {
entry:
  br label %def

call:
  call void %fp(ptr %fp)
  ret void

def:
  %fp = load ptr, ptr null
  br label %call
}
