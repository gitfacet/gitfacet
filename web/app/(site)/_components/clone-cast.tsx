/** Characters of the hero terminal (CloneTerminal): drawn from the waist up, cut by its top edge. */

const INK = "var(--brand-ink)";

/** Three fingers and a thumb, for a hand pointing up from the origin. */
const FINGERS = "M-4 -4 L-5.5 -11 M0 -5 V-13 M4 -4 L5.5 -11 M-5 1 L-11 -3";

/** Raised arm and open hand, turning at the shoulder (see `.gf-cast-arm` in home.css). */
function Arm({ sleeve, hand }: { sleeve: string; hand: string }) {
  return (
    <g className="gf-cast-arm" strokeLinecap="round">
      <path d="M75 92 L91 66" stroke={INK} strokeWidth="15" />
      <path d="M75 92 L91 66" stroke={sleeve} strokeWidth="10.5" />
      <g transform="translate(93.5 61) rotate(20)">
        <path d={FINGERS} stroke={INK} strokeWidth="7" />
        <circle r="7" fill={hand} />
        <path d={FINGERS} stroke={hand} strokeWidth="3.5" />
      </g>
    </g>
  );
}

function Finance() {
  const skin = "#c98d62";
  const hair = "#3a2418";
  return (
    <>
      <path d="M27 46 C24 22 37 16 48 16 C61 16 73 23 69 47 L73 68 C67 73 62 69 60 67 H36 C33 71 27 72 23 67 Z" fill={hair} />
      <Arm sleeve="#2548a6" hand={skin} />
      <path d="M41 58 H55 V76 H41 Z" fill={skin} />
      <path d="M15 100 C15 80 28 73 40 71 L48 84 L56 71 C68 73 81 80 81 100 Z" fill="#2548a6" />
      <path d="M40 71 L48 84 L56 71 L60 73 L48 99 L36 73 Z" fill="#fbfcfb" />
      <ellipse cx="48" cy="45" rx="16.5" ry="18.5" fill={skin} />
      <path d="M30.5 45 C29 28 39 23 49 23 C60 23 67 31 65.5 45 C59 42 52 37 48 31 C45 38 38 43 30.5 45 Z" fill={hair} />
      <g fill="none">
        <circle cx="41" cy="48" r="5.5" />
        <circle cx="55" cy="48" r="5.5" />
        <path d="M46.5 48 H49.5" />
        <path d="M43 57 Q48 61.5 53 57" strokeLinecap="round" />
      </g>
      <g fill={INK} stroke="none">
        <circle cx="41" cy="48" r="1.7" />
        <circle cx="55" cy="48" r="1.7" />
      </g>
    </>
  );
}

function Product() {
  const skin = "#f0c3a0";
  const hair = "#8a4b24";
  return (
    <>
      <Arm sleeve="#c8431f" hand={skin} />
      <path d="M41 58 H55 V76 H41 Z" fill={skin} />
      <path d="M15 100 C15 80 28 74 39 71 C43 79 53 79 57 71 C68 74 81 80 81 100 Z" fill="#c8431f" />
      <path d="M43 78 V89 M53 78 V89" stroke="#fbfcfb" strokeLinecap="round" />
      <ellipse cx="48" cy="44" rx="16.5" ry="18.5" fill={skin} />
      <path d="M31.5 45 C32 61 40 63.5 48 63.5 C56 63.5 64 61 64.5 45 C62 52 57 52.5 48 52.5 C39 52.5 34 52 31.5 45 Z" fill={hair} />
      <path d="M30 42 C25 25 35 16 44 19 C51 12 69 17 66 42 C63 39 62 35 61 32 C52 35 42 34 36 31 C34 35 33 39 30 42 Z" fill={hair} />
      <path d="M43 56 Q48 60.5 53 56 Z" fill="#fbfcfb" strokeWidth="1.5" />
      <g fill={INK} stroke="none">
        <circle cx="41.5" cy="44" r="2" />
        <circle cx="54.5" cy="44" r="2" />
      </g>
    </>
  );
}

function AccountingBot() {
  return (
    <>
      <Arm sleeve="#cbd2cf" hand="#e6b84a" />
      <path d="M48 12 V24" />
      <circle cx="48" cy="10" r="4" fill="#c8431f" />
      <path d="M42 58 H54 V70 H42 Z" fill="#cbd2cf" />
      <rect x="25" y="23" width="46" height="37" rx="6" fill="#e6b84a" />
      <rect x="31" y="29" width="34" height="23" rx="3" fill="#121518" />
      <g stroke="#8fd6a4" strokeLinecap="round" fill="none">
        <path className="gf-cast-blink" d="M40 35 V39 M56 35 V39" strokeWidth="3.5" />
        <path d="M43 45 Q48 49 53 45" />
      </g>
      {/* The body is a calculator. */}
      <rect x="22" y="67" width="52" height="40" rx="6" fill="#e6b84a" />
      <rect x="29" y="73" width="38" height="9" rx="2" fill="#8fd6a4" />
      <g fill="#fbfcfb" strokeWidth="1.5">
        <rect x="29" y="87" width="9" height="7" rx="1.5" />
        <rect x="43.5" y="87" width="9" height="7" rx="1.5" />
        <rect x="58" y="87" width="9" height="7" rx="1.5" />
      </g>
    </>
  );
}

const CHARACTERS = {
  finance: { Drawing: Finance, hello: "Hello! I'm in finance." },
  product: { Drawing: Product, hello: "Hey! Product here." },
  bot: { Drawing: AccountingBot, hello: "Beep. Hello, human." },
};
export type CharacterId = keyof typeof CHARACTERS;

/** Pops up behind the terminal, waves and says hello. Decorative: the tabs already name who clones. */
export function CastMember({ id }: { id: CharacterId }) {
  const { Drawing, hello } = CHARACTERS[id];
  return (
    <div className="gf-cast" aria-hidden>
      <p className="gf-cast-bubble">{hello}</p>
      <div className="gf-cast-window">
        <svg viewBox="0 0 118 98" focusable="false" fill="none" stroke={INK} strokeWidth="2.25" strokeLinejoin="round">
          <Drawing />
        </svg>
      </div>
    </div>
  );
}
