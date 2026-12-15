// Indexed sections of a file, by blob sha. A blob is the same text in every commit and repository,
// so entries survive new commits. The cache never decides who may read a file: callers only ask
// for blobs the person can read, so an entry exists only after someone allowed to read it did.
import { indexedBytes, type IndexedSection } from "./rank.ts";

export class SectionCache {
  private readonly map = new Map<string, { value: IndexedSection[]; bytes: number }>();
  private total = 0;
  private readonly maxBytes: number;
  constructor(maxBytes = 64 * 1024 * 1024) {
    this.maxBytes = maxBytes;
  }

  async get(key: string, build: () => Promise<IndexedSection[]>): Promise<IndexedSection[]> {
    const hit = this.map.get(key);
    if (hit) {
      this.map.delete(key);
      this.map.set(key, hit);
      return hit.value;
    }
    const value = await build();
    const bytes = indexedBytes(value);
    if (bytes <= this.maxBytes) {
      this.map.set(key, { value, bytes });
      this.total += bytes;
      while (this.total > this.maxBytes) {
        const oldest = this.map.keys().next().value as string;
        this.total -= this.map.get(oldest)!.bytes;
        this.map.delete(oldest);
      }
    }
    return value;
  }

  has(key: string): boolean {
    return this.map.has(key);
  }
  get size() {
    return this.map.size;
  }
}
