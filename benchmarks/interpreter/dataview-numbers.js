function benchmark() {
    var view = new DataView(new ArrayBuffer(64));
    var total = 0;
    for (var i = 0; i < 512; i++) {
        var little = (i & 1) === 0;
        view.setFloat64(0, i + 0.25, little);
        view.setFloat32(8, i * 0.5, little);
        view.setInt32(12, -i, little);
        view.setUint16(16, i * 3, little);
        view.setFloat16(18, (i % 16) + 0.5, !little);
        total += view.getFloat64(0, little) * 4 + view.getFloat32(8, little) * 2
            - view.getInt32(12, little) + view.getUint16(16, little)
            + view.getFloat16(18, !little) * 2;
    }
    view.setFloat64(24, -0, false);
    if (1 / view.getFloat64(24, false) !== -Infinity) return -1;
    return total;
}
var result = benchmark();
