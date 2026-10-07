var email = document.getElementById('email');
var tel = document.getElementById('tel');
var url = document.getElementById('url');
var search = document.getElementById('search');
var recipients = document.getElementById('recipients');
function updateInputs() {
    document.getElementById('email-status').textContent = 'Email: ' + (email.value || 'empty') + ' | ' + (email.validity.valid ? 'valid' : 'invalid');
    document.getElementById('tel-status').textContent = 'Telephone: ' + tel.value;
    document.getElementById('url-status').textContent = 'Website: ' + (url.value || 'empty') + ' | ' + (url.validity.valid ? 'valid' : 'invalid');
    document.getElementById('search-status').textContent = 'Search: ' + (search.value || 'empty');
    document.getElementById('recipients-status').textContent = 'Recipients: ' + (recipients.validity.valid ? 'valid' : 'invalid');
}
email.addEventListener('input', updateInputs);
tel.addEventListener('input', updateInputs);
url.addEventListener('input', updateInputs);
search.addEventListener('input', updateInputs);
recipients.addEventListener('input', updateInputs);
updateInputs();
