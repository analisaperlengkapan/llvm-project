; A carriage return ends a comment, as a line feed does.
@a = global i32 0 ; a@b = global i32 1
; c@c = global i32 2 ;
; both
define i32 @f(i32 %x) { ; f  %y = add i32 %x, 1 ; y  ret i32 %y
; end}
!0 = !{i32 1} ; 0!1 = !{i32 2}
!2 = !{i32 1} ; 0!3 = !{i32 3}
; list!list = !{!0, !1, ; more!2, !3}
