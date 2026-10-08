function benchmark() {
    var total = 0;
    for (var i = 0; i < 2048; i++) {
        var ascii = "0123456789abcdefghijklmnopqrstuv0123456789abcdefghijklmnopqrstuv0123456789abcdefghijklmnopqrstuv0123456789abcdefghijklmnopqrstuv0123456789abcdefghijklmnopqrstuv0123456789abcdefghijklmnopqrstuv";
        var unicode = "\u03bbunicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-unicode-\ud83d\ude00\ud800";
        total += ascii.length + unicode.length + ascii.charCodeAt(i & 31)
            + unicode.charCodeAt(unicode.length - 1);
    }
    return total;
}
var result = benchmark();
