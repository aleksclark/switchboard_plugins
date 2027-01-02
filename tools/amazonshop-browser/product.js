// No DOM text or browser errors cross the HTTP boundary except the validated offer.
const unknown = { status: 'unknown', stock: 'unknown' };
const action = { status: 'action_required', stock: 'unknown' };

export function validExpectation(value) {
  const exact = s => typeof s === 'string' && s.length <= 120 && s === s.trim()
    && !/[\p{C}…]|\s{2}|\.\.\./u.test(s);
  return value && [value.greeting, value.recipient, value.destination].every(exact)
    && /^Hello, .+/.test(value.greeting) && !/sign in/i.test(value.greeting)
    && /^Deliver to .+/.test(value.recipient) && /\S \d{5}(-\d{4})?$/.test(value.destination);
}

// Evaluated once, with website JavaScript disabled. Never send expected values,
// selectors, code, or other input from the caller into the page.
function snapshot() {
  const all = (selector, root = document) => Array.from(root.querySelectorAll(selector));
  function one(selector, root) {
    const nodes = all(selector, root);
    return nodes.length === 1 ? nodes[0] : null;
  }
  function text(node) {
    if (!node || node.closest('[hidden],[aria-hidden="true"],.aok-hidden,.a-hidden')
        || !node.checkVisibility({ visibilityProperty: true, opacityProperty: true })) return null;
    return node.textContent.replace(/\s+/g, ' ').trim();
  }
  const dp = one('#dp');
  const challenge = document.querySelector('form[action*="captcha" i], [id*="captcha" i], #authportal-main-section, #ap_email, #ap_password, #auth-mfa-otpcode, #challenge-container, form[name="signIn"]')
    || /robot check|captcha|verify (your|that)|security check|sign.in|enter the characters/i.test(document.title);
  if (challenge) return { challenge: true };
  const variantRows = all('[id^="variation_"]');
  const selections = variantRows.map(row => [row.id.slice('variation_'.length), text(one('.selection', row))]);
  const unsupported = document.querySelector('#twister-plus-inline-twister, [id^="inline-twister-"]')
    || (document.querySelector('#twister, #twister_feature_div') && !variantRows.length)
    || variantRows.some(row => !dp?.contains(row))
    || all('#twister .selection').some(node => !node.closest('[id^="variation_"]'));
  // Amazon can render new, used and wishlist forms with duplicate IDs. Only
  // read the unique primary new offer; never mix values across these forms.
  const boxes = all('#desktop_qualifiedBuyBox');
  const box = boxes.length === 1 && dp?.contains(boxes[0]) && boxes[0].closest('#newAccordionRow_0') ? boxes[0] : null;
  const scope = box || document;
  const prices = all('#dp #corePriceDisplay_desktop_feature_div .priceToPay .a-offscreen', scope);
  const sellers = all('#dp #sellerProfileTriggerId, #dp #merchantInfoFeature_feature_div .offer-display-feature-text-message:not(:has(#sellerProfileTriggerId))', scope)
    .filter(n => !box || text(n));
  // Only a marketplace merchant link or an explicit Amazon retail label.
  let seller = null;
  if (sellers.length === 1) {
    const node = sellers[0];
    if (node.matches('a#sellerProfileTriggerId[href^="/sp?"]') && new URL(node.href).searchParams.get('seller')) {
      seller = text(node);
    } else if (text(node) === 'Amazon.com') {
      seller = 'Amazon.com';
    }
  }
  const primary = '#dp #mir-layout-DELIVERY_BLOCK-slot-PRIMARY_DELIVERY_MESSAGE_LARGE';
  const dates = all(`${primary} .a-text-bold`, scope);
  const restricted = document.querySelector('#delivery-restriction-message, #exportsUndeliverable')
    || all(`${primary}, #deliveryBlockMessage`).some(node =>
      /cannot|can't|unable|not available|unavailable|not deliverable|does not ship|different (?:delivery )?location/i.test(node.textContent));
  const asin = one('input#ASIN', box?.closest('form#addToCart') || document);
  // The static header has a direct account-home link instead of the
  // JS-populated Sign Out menu. All three pinned labels still have to match.
  const account = one('#navbar #nav-link-accountList a[data-nav-ref="nav_youraccount_btn"][data-nav-role="signin"]');
  const home = account && new URL(account.href, document.baseURI);
  const personalized = home?.origin === 'https://www.amazon.com' && /^\/gp\/css\/homepage\.html(?:\/|$)/.test(home.pathname)
    && account.contains(one('#nav-link-accountList-nav-line-1')) && !document.querySelector('#nav-item-signout');
  const delivery = dates.length === 1 ? text(dates[0]) : null;

  return {
    greeting: text(one('#nav-link-accountList-nav-line-1')),
    signedIn: (one('#nav-item-signout')?.textContent.trim() === 'Sign Out' || personalized)
      && !document.querySelector('#nav-flyout-ya-signin, #nav-signin-tooltip'),
    recipient: text(one('#glow-ingress-line1')),
    destination: text(one('#glow-ingress-line2'))?.replace(/\u200c$/, ''),
    product: !!dp && !!text(one('#dp #productTitle')) && !!asin && dp.contains(asin)
      && !all('#dp input[name="ASIN"]').some(n => n.value !== asin.value),
    asin: asin?.value, selections, unsupported: !!unsupported,
    stock: restricted ? null : text(one('#dp #availability', scope)),
    price: prices.length === 1 ? text(prices[0]) || (box && text(one('#corePriceDisplay_desktop_feature_div .priceToPay', box))) : null,
    seller,
    delivery,
    offerPresent: !!(prices.length || sellers.length || dates.length),
  };
}

// Permit only a date or an exact delivery window, never surrounding address text.
const deliveryWindow = /^(?:Today|Tomorrow|Overnight) (?:[1-9]|1[0-2]) [AP]M - (?:[1-9]|1[0-2]) [AP]M$/;
const date = /^(?:Today|Tomorrow|(?:(?:Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday), )?(?:January|February|March|April|May|June|July|August|September|October|November|December) (?:[1-9]|[12]\d|3[01]))$/;

function interpret(page, item, expected) {
  if (page.challenge || !page.signedIn || !validExpectation(expected)
      || page.greeting !== expected.greeting || page.recipient !== expected.recipient
      || page.destination !== expected.destination) return action;
  if (!page.product || page.asin !== item.asin || page.unsupported) return unknown;
  const selected = new Map(page.selections);
  if (selected.size !== page.selections.length || selected.size !== Object.keys(item.variant).length
      || Object.entries(item.variant).some(([key, value]) => selected.get(key) !== value)) return unknown;

  if (/^(?:Currently unavailable|Out of Stock)\.?$/i.test(page.stock) && !page.offerPresent) {
    return { status: 'observed', stock: 'out_of_stock' };
  }
  const { price, seller, delivery } = page;
  if (!/^(?:In Stock|Only [1-9]\d? left in stock(?: - order soon)?)\.?$/i.test(page.stock)
      || !/^\$\d{1,7}\.\d{2}$/.test(price) || !(date.test(delivery) || deliveryWindow.test(delivery))
      || !seller || !/^[a-zA-Z0-9][a-zA-Z0-9 &.'-]{0,63}$/.test(seller) || /\d{5}/.test(seller)) return unknown;
  const identities = [expected.greeting.slice('Hello, '.length), expected.recipient.slice('Deliver to '.length),
    expected.destination.split(' ').slice(0, -1).join(' ')];
  if (identities.some(value => seller.toLowerCase().includes(value.toLowerCase()))) return unknown;
  return { status: 'observed', stock: 'in_stock', price, seller, delivery };
}

// The CLI always supplies the canonical product URL. Tests substitute a loopback
// fixture here, not via a runtime URL setting or a special HTTP argument.
export async function readProduct(context, url, item, expected) {
  const page = await context.newPage();
  let attempted = false;
  let blocked = false;
  try {
    await page.route('**/*', async route => {
      const req = route.request();
      if (attempted || req.method() !== 'GET' || req.url() !== url || !req.isNavigationRequest()
          || req.frame() !== page.mainFrame()) return route.abort();
      attempted = true;
      // route.continue() would follow redirects, including to sign-in or another product.
      let response;
      try {
        response = await route.fetch({ maxRedirects: 0, timeout: 15000 });
        if (response.status() !== 200 || !/^text\/html\b/i.test(response.headers()['content-type'])) {
          blocked = true;
          await route.abort();
          return;
        }
        await route.fulfill({ response, headers: {
          'content-type': 'text/html; charset=utf-8',
          'content-security-policy': "default-src 'none'; style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'; sandbox",
          'cache-control': 'no-store',
        } });
      } catch {
        // Routing failures are asynchronous and can contain sensitive diagnostics.
        await route.abort().catch(() => {});
      } finally {
        await response?.dispose().catch(() => {});
      }
    });
    await page.goto(url, { waitUntil: 'load', timeout: 18000 });
    if (blocked || !attempted || page.url() !== url) return action;
    return interpret(await page.evaluate(snapshot), item, expected);
  } catch {
    return blocked ? action : unknown;
  } finally {
    await page.close();
  }
}
