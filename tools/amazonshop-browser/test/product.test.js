import assert from 'node:assert/strict';
import test from 'node:test';
import { validExpectation } from '../product.js';
import { expected, fixtures, item, offer, inStock, outOfStock, variations } from './fixtures.js';

test('reject incomplete or generic signed-out expectations', () => {
  assert.equal(validExpectation(expected), true);
  for (const bad of [{ greeting: 'Hello, sign in' }, { recipient: 'Deliver to' }, { destination: '00000' }]) {
    assert.equal(validExpectation({ ...expected, ...bad }), false);
  }
});

test('isolated browser checks only exact product, account, destination, variant and offer', async t => {
  const f = await fixtures(t);
  const unknown = { status: 'unknown', stock: 'unknown' };
  const action = { status: 'action_required', stock: 'unknown' };
  const modern = inStock.replace('<a id="nav-item-signout">Sign Out</a>', '')
    .replace('<span id="nav-link-accountList-nav-line-1">Hello, ExampleUser</span>',
      '<div id="navbar"><div id="nav-link-accountList"><a data-nav-ref="nav_youraccount_btn" data-nav-role="signin" href="https://www.amazon.com/gp/css/homepage.html"><span id="nav-link-accountList-nav-line-1">Hello, ExampleUser</span></a></div></div>')
    .replace('FixtureCity 00000', 'FixtureCity 00000\u200c')
    .replace('Friday, June 12', 'Overnight 4 AM - 8 AM')
    .replace('<input', '<div id="newAccordionRow_0"><form id="addToCart"><input')
    .replace('<div id="availability">', '<div id="desktop_qualifiedBuyBox"><div id="availability">')
    .replace('<script>', '</div></form></div><div id="usedAccordionRow"><input id="ASIN" name="ASIN" value="B00000TEST"><div id="availability">Currently unavailable.</div></div><script>');
  const cases = [
    ['static account and scoped offer', modern, { ...offer, delivery: 'Overnight 4 AM - 8 AM' }],
    ['sign-in link', modern.replace('/gp/css/homepage.html', '/ap/signin'), action],
    ['mismatched destination', modern.replace('FixtureCity', 'Other'), action],
    ['conflicting ASIN', modern.replace('value="B00000TEST"', 'value="B00000FAKE"'), unknown],
    ['delivery includes recipient', modern.replace('8 AM', '8 AM ExamplePerson'), unknown],
    ['exact', inStock, offer],
    ['unavailable', outOfStock, { status: 'observed', stock: 'out_of_stock' }],
    ['redirect', 'redirect', action],
    ['network error', 'reset', unknown],
    ['challenge', `${inStock}<form action="/validateCaptcha"></form>`, action],
    ['signed out', inStock.replace('ExampleUser', 'sign in'), action],
    ['no signout', inStock.replace('Sign Out', 'Sign In'), action],
    ['different recipient', inStock.replace('ExamplePerson', 'Other'), action],
    ['same ZIP, different destination', inStock.replace('FixtureCity', 'Other'), action],
    ['duplicate destination', `${inStock}<div id="glow-ingress-line2">Other</div>`, action],
    ['substituted child', inStock.replace(item.asin, 'B00000FAKE'), unknown],
    ['wrong selected value', inStock.replace('Navy', 'Blue'), unknown],
    ['incomplete selection', inStock.replace('Large', ''), unknown],
    ['duplicate variation', inStock.replace(variations, variations + variations), unknown],
    ['conflicting stock', inStock.replace('In Stock.', 'Currently unavailable.'), unknown],
    ['unknown stock', inStock.replace('In Stock.', 'Not In Stock'), unknown],
    ['hidden stock', inStock.replace('id="availability"', 'hidden id="availability"'), unknown],
    ['multiple prices', inStock.replace('$19.95', '$19.95</span><span class="a-offscreen">$0.00'), unknown],
    ['unsafe delivery', inStock.replace('Friday, June 12', expected.destination), unknown],
    ['private seller', inStock.replace('Fixture Shop', 'ExamplePerson'), unknown],
    ['unverified seller', inStock.replace('/sp?seller=FIXTURE', '/unrelated'), unknown],
    ['restricted shipping', `${inStock}<div id="delivery-restriction-message">Restricted</div>`, unknown],
    ['conflicting shipping', inStock.replace('FREE delivery', 'Cannot ship'), unknown],
    ['no variant provided', inStock, unknown, {}],
    ['non-variant product', inStock.replace(variations, ''), offer, {}],
  ];
  for (const [name, html, result, variant = item.variant] of cases) {
    f.html = html;
    assert.deepEqual(await f.check({ ...item, variant }), result, name);
  }
  assert.deepEqual(f.requests, Array(cases.length).fill(`GET /dp/${item.asin}`));
});
