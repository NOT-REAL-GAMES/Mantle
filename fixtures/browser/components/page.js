// The document and its stylesheet are both constructed by the module.
const sheet = document.createElement('style');
const baseCSS = 'body {margin:0;padding:32px;background:#f0f6f4;color:#193d35}'
    + 'main {max-width:800px;margin:0 auto} h1 {font-size:32px}'
    + '.card {background:white;padding:16px;margin:12px 0;border:1px solid #ccdfd9;border-radius:10px}'
    + 'button {background:#196953;color:white;padding:12px 20px;border-radius:8px}';
sheet.textContent = baseCSS + '.card {color:#196953}';
document.head.appendChild(sheet);

class Card {
    constructor(id, title) {
        this.id = id;
        this.title = title;
        this.element = document.createElement('article');
        Object.assign(this.element, {className: 'card', textContent: this.label()});
    }
    label() { return ('' + this.id).padStart(2, '0') + ' / ' + this.title; }
    get node() { return this.element; }
}
class ReadableCard extends Card {
    label() { return super.label().replaceAll('_', ' '); }
}

const main = document.createElement('main');
const heading = document.createElement('h1');
heading.textContent = 'JavaScript components.';
const intro = document.createElement('p');
intro.textContent = 'Classes create these cards. A live stylesheet changes their color when another card is added.';
const list = document.createElement('section');
const attributes = Object.entries({id: 'component-list', 'aria-label': 'Generated cards'});
for (let i = 0; i < attributes.length; i++) list.setAttribute(attributes[i][0], attributes[i][1]);
const status = document.createElement('p');
status.id = 'component-status';
const button = document.createElement('button');
button.textContent = 'Add and restyle';
const titles = Object.values({first: 'First_card', second: 'Second_card', third: 'Third_card'});
let count = 0;
const appendCard = (title) => {
    count += 1;
    const card = new ReadableCard(count, title);
    list.appendChild(card.node);
    status.textContent = 'Cards: ' + count;
};
main.append(heading, intro, list, status, button);
document.body.appendChild(main);
for (let i = 0; i < titles.length; i++) appendCard(titles[i]);
button.addEventListener('click', () => {
    appendCard('Added_card');
    sheet.textContent = baseCSS + '.card {color:#274b9f}';
});
