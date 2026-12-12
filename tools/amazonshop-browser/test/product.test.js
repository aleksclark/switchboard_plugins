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
  const cases = [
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
