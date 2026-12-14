define void @test_none(ptr captures(none) %p) {
  ret void
}
define void @test_address(ptr captures(address) %p) {
  ret void
}
define void @test_address_is_null(ptr captures(address_is_null) %p) {
  ret void
}
define void @test_address_provenance(ptr captures(address, provenance) %p) {
  ret void
}
define void @test_address_read_provenance(ptr captures(address, read_provenance) %p) {
  ret void
}
define ptr @test_ret(ptr captures(ret: address, provenance) %p) {
  ret ptr %p
}
define ptr @test_address_is_null_and_ret(ptr captures(address_is_null, ret: address, provenance) %p) {
  ret ptr %p
}
define void @test_address_and_ret_none(ptr captures(address, ret: none) %p) {
  ret void
}
define void @test_duplicate(ptr captures(address) %p) {
  ret void
}
define void @test_duplicate_read_provenance(ptr captures(provenance) %p) {
  ret void
}
define void @test_duplicate_address_is_null(ptr captures(address) %p) {
  ret void
}
define void @test_ret_none(ptr captures(none) %p) {
  ret void
}
