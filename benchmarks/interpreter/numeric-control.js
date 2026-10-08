function benchmark() {
    var total = 0;
    for (var i = 0; i < 8192; i++) total += (i * 17 + 3) % 997;
    return total;
}
var result = benchmark();
