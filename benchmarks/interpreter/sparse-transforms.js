function benchmark() {
    var total = 0;
    for (var round = 0; round < 16; round++) {
        var sparse = new Array(4096);
        for (var i = 0; i < 16; i++) sparse[i * 257] = i + 1;
        var mapped = sparse.map(function (value, index) { return value + index; });
        var filtered = mapped.filter(function (value) { return value % 2 === 1; });
        if (1 in mapped) return -1;
        total += mapped.length + filtered.length
            + filtered.reduce(function (sum, value) { return sum + value; }, 0);
    }
    return total;
}
var result = benchmark();
