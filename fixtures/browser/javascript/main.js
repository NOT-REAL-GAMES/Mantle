var count = 0;
var result = document.getElementById('result');
function update() { result.textContent = 'Count: ' + count; }
document.getElementById('add').addEventListener('click', function () {
    count += 1;
    update();
});
update();
