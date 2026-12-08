declare void @g(i32)

define i32 @f(i32 %a) {
entry:
  br label %def
use_call:
  call void @g(i32 %x)
  br label %use_bin
use_bin:
  %b = add i32 %x, %y
  br label %use_cmp
use_cmp:
  %check = icmp eq i32 %b, %z
  br label %use_select
use_select:
  %s = select i1 %check, i32 %b, i32 %z
  br label %use_switch
use_switch:
  switch i32 %z, label %merge []
merge:
  %p = phi i32 [ %b, %use_switch ], [ %z, %use_cond ]
  br label %done
use_cond:
  br i1 %cmp, label %merge, label %done
def:
  %x = add i32 %a, 1
  %y = mul i32 %x, 2
  %z = sub i32 %y, 3
  %cmp = icmp ne i32 %z, 0
  br i1 %cmp, label %use_call, label %use_cond
done:
  %q = phi i32 [ %p, %merge ], [ %z, %use_cond ]
  ret i32 %q
}
