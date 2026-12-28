import { command, query, subscription } from "./transport";
import type { ClassicFaces } from "@/types/generated";

export const faceApi = {
  list: query<ClassicFaces>("classic_faces"),
  /** Opens a folder picker; null when cancelled. */
  import: query<ClassicFaces | null>("import_classic_faces"),
  remove: query("remove_classic_faces"),
  image: command<{ digest: string }, string>("classic_face_image"),
  changed: subscription<ClassicFaces>("utalk-faces"),
};
