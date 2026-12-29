# Prints only the NotificationRecord blocks of the Clock apps from `dumpsys notification --noredact`.
# A block starts at a line containing "NotificationRecord(" and runs until the next such line or a
# line indented less than the block's first line.
function indent(s) { match(s, /^ */); return RLENGTH }
{
  if ($0 ~ /NotificationRecord\(/) {
    keep = ($0 ~ /pkg=(com\.google\.android\.deskclock|com\.sec\.android\.app\.clockpackage)/)
    base = indent($0)
    if (keep) print
    next
  }
  if (keep) {
    if ($0 !~ /^ *$/ && indent($0) <= base) { keep = 0; next }
    print
  }
}
