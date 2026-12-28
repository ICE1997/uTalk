import { create } from "zustand";
import { faceApi } from "@/api/faces";
import type { ClassicFace, ClassicFaces } from "@/types/generated";

type FaceState = {
  faces: ClassicFace[];
  /** Both the animated image and the thumbnail digest map to the face. */
  byDigest: Map<string, ClassicFace>;
};

export const useFaces = create<FaceState>(() => ({
  faces: [],
  byDigest: new Map(),
}));

const images = new Map<string, Promise<string>>();

function apply({ faces }: ClassicFaces) {
  images.clear();
  const byDigest = new Map<string, ClassicFace>();
  for (const face of faces) {
    byDigest.set(face.thumb, face);
    byDigest.set(face.image, face);
  }
  useFaces.setState({ faces, byDigest });
}

let started: Promise<void> | undefined;
let following = false;
/** Load the imported faces once and follow later imports. */
export function loadFaces() {
  started ??= (async () => {
    if (!following) {
      following = true;
      void faceApi.changed((e) => apply(e.payload));
    }
    try {
      apply(await faceApi.list());
    } catch {
      started = undefined;
    }
  })();
  return started;
}

export function faceImage(digest: string) {
  let url = images.get(digest);
  if (!url) {
    url = faceApi.image({ digest });
    images.set(digest, url);
    url.catch(() => images.delete(digest));
  }
  return url;
}

export function faceName(digest: string) {
  return useFaces.getState().byDigest.get(digest)?.name;
}

export async function importFaces() {
  const result = await faceApi.import();
  if (result) apply(result);
  return result;
}

export async function removeFaces() {
  await faceApi.remove();
  apply({ faces: [] });
}
