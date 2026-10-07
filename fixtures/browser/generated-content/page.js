const main = document.createElement('main');
const heading = document.createElement('h1');
heading.textContent = 'Built by JavaScript.';
const intro = document.createElement('p');
intro.textContent = 'An empty HTML body becomes a document through a module running in Rustscript.';
const list = document.createElement('section');
list.id = 'generated-list';
const status = document.createElement('p');
status.id = 'generated-status';
const button = document.createElement('button');
button.textContent = 'Add a card';
let count = 0;
const appendCard = () => {
    const card = document.createElement('div');
    card.className = 'card';
    count += 1;
    card.textContent = 'Generated card ' + count;
    list.appendChild(card);
    const matches = document.querySelectorAll('#generated-list > .card');
    status.textContent = 'Cards: ' + matches.length;
};
main.appendChild(heading);
main.appendChild(intro);
main.appendChild(list);
main.appendChild(status);
main.appendChild(button);
document.body.appendChild(main);
for (let i = 0; i < 3; i++) appendCard();
button.addEventListener('click', () => appendCard());
// Lexical/module bindings are deliberately absent from the window object.
if (this !== undefined || window.appendCard !== undefined || window.count !== undefined) {
    throw new Error('Module scope leaked into the global object');
}
