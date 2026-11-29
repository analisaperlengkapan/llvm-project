$any_global = comdat any
$exact = comdat exactmatch
$largest = comdat largest
$nodedup = comdat nodeduplicate
$samesize = comdat samesize
$f = comdat any
$g = comdat largest

@any_global = global i32 0, comdat
@exact = global i32 1, comdat($exact)
@largest = global i32 2, section ".data.largest", comdat($largest), align 8
@nodedup = global i32 3, comdat($nodedup)
@samesize = global i32 4, comdat($samesize)

define void @f() comdat {
  ret void
}

define void @g() comdat($g) align 16 {
  ret void
}

$"foo bar" = comdat any

@"quoted global" = global i32 5, comdat($"foo bar")
