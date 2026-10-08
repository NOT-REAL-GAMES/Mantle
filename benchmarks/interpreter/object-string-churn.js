function benchmark() {
    var total = 0;
    for (var i = 0; i < 384; i++) {
        var text = "item:" + (i % 10) + ":payload";
        var original = { index: i, text: text, enabled: (i & 1) === 0 };
        var copy = { ...original, extra: i + 1 };
        total += copy.index + copy.extra + copy.text.length + (copy.enabled ? 3 : 0);
    }
    return total;
}
var result = benchmark();
