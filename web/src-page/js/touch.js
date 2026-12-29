// Playing with fingers: a pad for walking at the left, buttons at the right, and the rest of the
// picture turns the view. The client gets keys and mouse buttons from here, so it does not know
// what a button looks like or where it is.

const FORM = 1;
const MENU = 2;
const CHAT = 4;
// A tap on "Sneak" that is shorter than this, in milliseconds, keeps it on until the next one.
const TAP = 250;
// Pushed this far beyond its edge, the pad makes the player run.
const RUN = 1.35;

// Buttons at the right, row by row: what is on them, and the key or mouse button they stand for.
const ACTIONS = [
  { name: 'jump', label: 'Jump', arrow: 'M12 5 21 18H3Z', key: 'Space' },
  { name: 'place', label: 'Place', button: 2 },
  { name: 'sneak', label: 'Sneak', arrow: 'M12 19 3 6H21Z', key: 'ShiftLeft', sticks: true },
  { name: 'action', label: 'Dig', button: 0 },
];
// What the client says the last two would do now, and how to write that: large, and small below.
const WORDS = {
  dig: ['Dig'],
  hit: ['Hit'],
  use: ['Use'],
  place: ['Place'],
  item: ['Use', 'item'],
};
const BAR = [
  { label: 'Items', key: 'KeyI' },
  { label: 'Chat', key: 'KeyT', types: true },
  { label: 'More', opens: true },
  { label: 'Menu', key: 'Escape' },
];
const MORE = [
  { label: 'Command', key: 'Slash', types: true },
  { label: 'Chat history', key: 'F10' },
  { label: 'Drop item', key: 'KeyQ' },
  { label: 'Fly', key: 'KeyK' },
  { label: 'Fast', key: 'KeyJ' },
  { label: 'Camera', key: 'KeyC' },
  { label: 'Map', key: 'KeyV' },
  { label: 'Coordinates', key: 'KeyX' },
];

const make = (kind, className, text = '') => {
  const element = document.createElement(kind);
  element.className = className;
  element.textContent = text;
  return element;
};

// `game` is the client's module. Returns what the client has to call.
export function touchControls(game, stage, canvas) {
  const layer = make('div', '');
  layer.id = 'touch';
  layer.hidden = true;
  const pad = make('div', 'pad');
  const knob = make('div', 'knob');
  pad.append(knob);
  const actions = make('div', 'actions');
  const bar = make('div', 'bar');
  const more = make('div', 'more');
  more.hidden = true;
  const close = make('button', 'close', 'Close');
  close.type = 'button';
  layer.append(pad, actions, bar, more, close);
  stage.append(layer);

  // An iPad reports its mouse but cannot give it to the game, so there it counts as a finger.
  const canCatchMouse = 'requestPointerLock' in canvas;
  const isFinger = (event) => event.pointerType !== 'mouse' || !canCatchMouse;
  let on = false;
  let started = false;
  let open = 0;
  // Fingers on the picture by pointer id: { kind: 'walk' | 'look' | 'menu' | 'none', x, y }.
  const fingers = new Map();
  // What to do when a button is let go, by pointer id.
  const held = new Map();
  let sneaks = false;

  const place = (event) => {
    const box = canvas.getBoundingClientRect();
    return [event.clientX - box.left, event.clientY - box.top];
  };
  const press = (what, down) =>
    what.key ? game.touch_key(what.key, down) : game.touch_button(what.button, down);
  const tap = (key) => {
    game.touch_key(key, true);
    game.touch_key(key, false);
  };

  // --- the pad ---

  let middle = null;
  let runs = false;
  function run(yes) {
    if (runs === yes) return;
    runs = yes;
    pad.classList.toggle('runs', yes);
    game.touch_key('KeyE', yes);
  }
  function walk(x, y) {
    const radius = pad.offsetWidth / 2;
    const [dx, dy] = [(x - middle.x) / radius, (y - middle.y) / radius];
    const far = Math.hypot(dx, dy);
    const shorter = far > 1 ? 1 / far : 1;
    knob.style.transform = `translate(${dx * shorter * radius}px, ${dy * shorter * radius}px)`;
    game.touch_stick(dx * shorter, dy * shorter);
    run(far > RUN && -dy > Math.abs(dx));
  }
  function startWalking(x, y) {
    // The pad comes to the thumb, but stays whole in the picture.
    const radius = pad.offsetWidth / 2;
    const within = (at, size) => Math.min(Math.max(at, radius + 4), size - radius - 4);
    middle = { x: within(x, canvas.clientWidth), y: within(y, canvas.clientHeight) };
    pad.style.left = `${middle.x - radius}px`;
    pad.style.top = `${middle.y - radius}px`;
    pad.style.bottom = 'auto';
    pad.classList.add('held');
    walk(x, y);
  }
  function stopWalking() {
    middle = null;
    pad.removeAttribute('style');
    knob.removeAttribute('style');
    pad.classList.remove('held');
    game.touch_stick(0, 0);
    run(false);
  }

  // --- fingers on the picture ---

  const has = (kind) => [...fingers.values()].some((finger) => finger.kind === kind);

  function down(event) {
    if (!started) return;
    if (!isFinger(event)) {
      use(false);
      return;
    }
    use(true);
    event.preventDefault();
    more.hidden = true;
    if (document.activeElement === document.body) canvas.focus({ preventScroll: true });
    try {
      canvas.setPointerCapture(event.pointerId);
    } catch {
      // The finger is gone already.
    }
    const [x, y] = place(event);
    let kind = 'look';
    if (open) {
      kind = has('menu') ? 'none' : 'menu';
      if (kind === 'menu') {
        game.touch_pointer(x, y, -1, false);
        game.touch_pointer(x, y, 0, true);
      } else {
        // A second finger is the right mouse button where the first one is: it puts down one item.
        const first = [...fingers.values()].find((finger) => finger.kind === 'menu');
        game.touch_pointer(first.x, first.y, 2, true);
        game.touch_pointer(first.x, first.y, 2, false);
      }
    } else if (game.touch_slot(x, y)) {
      kind = 'none';
    } else if (x < canvas.clientWidth * 0.45 && y > canvas.clientHeight * 0.3 && !has('walk')) {
      kind = 'walk';
      startWalking(x, y);
    } else if (has('look')) {
      kind = 'none';
    }
    fingers.set(event.pointerId, { kind, x, y });
  }

  function move(event) {
    const finger = fingers.get(event.pointerId);
    if (!finger) return;
    const [x, y] = place(event);
    if (finger.kind === 'walk') walk(x, y);
    if (finger.kind === 'look') game.touch_turn(x - finger.x, y - finger.y);
    if (finger.kind === 'menu') game.touch_pointer(x, y, -1, false);
    [finger.x, finger.y] = [x, y];
  }

  function up(event) {
    const finger = fingers.get(event.pointerId);
    if (!finger) return;
    fingers.delete(event.pointerId);
    if (finger.kind === 'walk') stopWalking();
    if (finger.kind === 'menu') game.touch_pointer(finger.x, finger.y, 0, false);
  }

  canvas.addEventListener('pointerdown', down);
  canvas.addEventListener('pointermove', move);
  canvas.addEventListener('pointerup', up);
  canvas.addEventListener('pointercancel', up);
  // Without these the browser makes mouse clicks of the fingers, zooms in and selects texts.
  canvas.addEventListener('touchstart', (event) => on && event.preventDefault(), { passive: false });
  canvas.addEventListener(
    'touchend',
    (event) => {
      if (!on) return;
      event.preventDefault();
      // Browsers only show their keyboard from here, not a frame later when the client asks.
      const last = event.changedTouches[0];
      if (open && last) game.touch_type(last.clientY - canvas.getBoundingClientRect().top);
    },
    { passive: false },
  );

  // --- buttons ---

  function release(id) {
    held.get(id)?.();
    held.delete(id);
  }

  for (const what of ACTIONS) {
    const button = make('button', `round ${what.name}`, what.arrow ? '' : what.label);
    button.type = 'button';
    if (what.arrow) {
      button.setAttribute('aria-label', what.label);
      button.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="${what.arrow}"/></svg>`;
    }
    button.tabIndex = -1;
    let last = null;
    button.addEventListener('pointerdown', (event) => {
      event.preventDefault();
      if (held.has(event.pointerId)) return;
      button.setPointerCapture?.(event.pointerId);
      const since = performance.now();
      const wasOn = what.sticks && sneaks;
      press(what, true);
      button.classList.add('held');
      last = { id: event.pointerId, x: event.clientX, y: event.clientY };
      held.set(event.pointerId, () => {
        last = null;
        if (what.sticks) {
          sneaks = !wasOn && open === 0 && performance.now() - since < TAP;
          if (sneaks) return;
        }
        press(what, false);
        button.classList.remove('held');
      });
    });
    // The thumb that digs can look around too.
    button.addEventListener('pointermove', (event) => {
      if (last?.id !== event.pointerId) return;
      game.touch_turn(event.clientX - last.x, event.clientY - last.y);
      [last.x, last.y] = [event.clientX, event.clientY];
    });
    for (const kind of ['pointerup', 'pointercancel', 'lostpointercapture']) {
      button.addEventListener(kind, (event) => release(event.pointerId));
    }
    what.element = button;
    actions.append(button);
  }

  function write(name, large, small = '') {
    const { element } = ACTIONS.find((what) => what.name === name);
    element.replaceChildren(large, ...(small ? [make('small', '', small)] : []));
  }

  function choose(what) {
    if (what.opens) {
      more.hidden = !more.hidden;
      return;
    }
    more.hidden = true;
    // This has to happen while the browser handles the finger.
    if (what.types) game.touch_type(undefined);
    tap(what.key);
  }
  for (const [list, parent] of [[BAR, bar], [MORE, more]]) {
    for (const what of list) {
      const button = make('button', '', what.label);
      button.type = 'button';
      button.tabIndex = -1;
      button.addEventListener('click', () => choose(what));
      parent.append(button);
    }
  }
  close.tabIndex = -1;
  close.addEventListener('click', () => tap('Escape'));
  // The keyboard stays with the game when a button is touched.
  layer.addEventListener('pointerdown', (event) => event.preventDefault());
  layer.addEventListener('mousedown', (event) => event.preventDefault());
  layer.addEventListener('contextmenu', (event) => event.preventDefault());

  // Lets go of everything: a menu has opened, or the page is hidden.
  function letGo() {
    for (const finger of fingers.values()) {
      if (finger.kind === 'walk') stopWalking();
      if (finger.kind === 'menu') game.touch_pointer(finger.x, finger.y, 0, false);
      finger.kind = 'none';
    }
    for (const id of [...held.keys()]) release(id);
    if (sneaks) {
      sneaks = false;
      game.touch_key('ShiftLeft', false);
      ACTIONS.find((what) => what.sticks).element.classList.remove('held');
    }
  }
  document.addEventListener('visibilitychange', () => document.hidden && on && letGo());

  // --- size and place ---

  // The keyboard covers the page instead of making it smaller, and some browsers push the page up.
  const view = window.visualViewport;
  function resize() {
    if (!on || !view) return;
    const covered = open && window.innerHeight - view.height > 120;
    stage.style.height = covered ? `${view.height}px` : '';
    stage.style.top = covered ? `${view.offsetTop}px` : '';
    if (covered) window.scrollTo(0, 0);
  }
  view?.addEventListener('resize', resize);
  view?.addEventListener('scroll', resize);

  function use(yes) {
    if (on === yes) return;
    if (on) letGo();
    on = yes;
    game.touch_mode(yes);
    layer.hidden = !(on && started);
    if (!on) stage.removeAttribute('style');
  }
  if (!canCatchMouse || window.matchMedia('(pointer: coarse)').matches) use(true);

  return {
    // There is a world to play in.
    start() {
      started = true;
      layer.hidden = !on;
    },
    stop() {
      started = false;
      layer.hidden = true;
    },
    onOpen(what) {
      if (!open !== !what && on) letGo();
      open = what;
      more.hidden = true;
      layer.classList.toggle('open', what !== 0);
      layer.classList.toggle('chat', what === CHAT);
      layer.dataset.open = what & MENU ? 'menu' : what & FORM ? 'form' : what ? 'chat' : '';
      resize();
    },
    onAim(first, second) {
      const [large] = WORDS[first];
      write('action', large, first === 'use' ? 'hold: dig' : '');
      write('place', ...WORDS[second]);
    },
    onHotbar(left, top, right, bottom) {
      const [width, height] = [canvas.clientWidth, canvas.clientHeight];
      if (right <= left) return;
      // Hearts and the like are above the slots and about as high.
      const above = height - top + (bottom - top) * 1.1;
      layer.style.setProperty('--hotbar', `${Math.max(0, Math.round(above))}px`);
      layer.style.setProperty('--beside', `${Math.max(0, Math.round(Math.min(left, width - right)))}px`);
      layer.classList.toggle('narrow', Math.min(left, width - right) < 190);
    },
  };
}
