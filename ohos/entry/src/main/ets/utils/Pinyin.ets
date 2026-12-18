// 拼音和九宫格共用同一份离线词表。仅保存当前按键，不读取或记录远端文本。
import { PINYIN_DATA } from './PinyinData';
import { PINYIN_PHRASES } from './PinyinPhrases';

export interface PinyinCandidate {
  text: string;
  spelling: string;
}

interface PinyinGroup {
  spelling: string;
  words: string[];
}

const PINYIN_DIGITS = '22233344455566677778889999';
const pinyinIndex: Map<string, PinyinGroup[]> = new Map();

function indexGroup(key: string, group: PinyinGroup): void {
  const groups = pinyinIndex.get(key);
  if (groups) {
    groups.push(group);
  } else {
    pinyinIndex.set(key, [group]);
  }
}

function indexRows(rows: string[], single: boolean): void {
  for (const line of rows) {
    const parts = line.split(' ');
    const spelling = parts[0];
    const group: PinyinGroup = { spelling, words: single ? parts[1].split('') : [parts[1]] };
    let digits = '';
    for (let i = 0; i < spelling.length; i++) {
      digits += PINYIN_DIGITS.charAt(spelling.charCodeAt(i) - 97);
    }
    indexGroup(spelling, group);
    indexGroup(digits, group);
  }
}

export class PinyinComposition {
  keys: string;
  pages: PinyinCandidate[][] = [];

  constructor(keys: string = '') {
    this.keys = keys;
    if (!keys) return;
    if (pinyinIndex.size === 0) {
      indexRows(PINYIN_PHRASES, false);
      indexRows(PINYIN_DATA, true);
    }

    // 按键越长，匹配越优先。九宫格同码的不同读音交替显示，避免整页都是同一个读音。
    const narrow = keys[0] >= '2' && keys[0] <= '9';
    const capacity = narrow ? 12 : 19;
    let page: PinyinCandidate[] = [];
    let width = 0;
    const seen = new Set<string>();
    for (let n = keys.length; n > 0; n--) {
      const groups = pinyinIndex.get(keys.slice(0, n));
      if (!groups) continue;
      let more = true;
      for (let rank = 0; more; rank++) {
        more = false;
        for (const group of groups) {
          if (rank >= group.words.length) continue;
          if (rank + 1 < group.words.length) more = true;
          const word = group.words[rank];
          if (seen.has(word)) continue;
          seen.add(word);
          const size = word.length + 1;
          if (width + size > capacity && page.length > 0) {
            this.pages.push(page);
            page = [];
            width = 0;
          }
          page.push({ text: word, spelling: group.spelling });
          width += size;
        }
      }
    }
    if (page.length > 0) this.pages.push(page);
  }
}
