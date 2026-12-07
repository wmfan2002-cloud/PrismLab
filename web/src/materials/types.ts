/** Project materials contract: MATERIALS-2026-10-28-project-workspace/API.md. */
export type MaterialRef = { material_id: string; version: string };
export type MaterialOrigin = { task_id: string; run_id: string | null; revision: number };
export type MaterialAuthor = { role: 'user' | 'coordinator' | 'executor'; instance_id: string | null };
export type MaterialContent =
  | { kind: 'markdown'; text: string }
  | { kind: 'workspace_file'; path: string }
  | { kind: 'external_link'; url: string };
export type MaterialWrite = {
  command_id: string; title: string; category: string; tags: string[];
  content: MaterialContent; change_note: string; origin: MaterialOrigin | null; inputs: MaterialRef[];
};
export type MaterialCreate = MaterialWrite & { material_id: string };
export type MaterialUpdate = MaterialWrite & { expected_version: string };
export type MaterialView = {
  material_id: string; version: string; latest_version: string;
  title: string; category: string; tags: string[];
  kind: MaterialContent['kind']; change_note: string; author: MaterialAuthor;
  origin: MaterialOrigin | null; inputs: MaterialRef[]; created_at_ms: string;
  shared_source?: { publication_id: string; project_id: string; conversation_id: string; conversation_name: string; material_id: string; version: string; origin: MaterialOrigin | null } | null;
  content: {
    media_type: string; byte_length: string; file_name: string | null;
    source_path: string | null; external_url: string | null;
    preview: 'text' | 'image' | 'pdf' | 'download' | 'link'; text: string | null;
  };
};
export type PublishedMaterial = { publication_id: string; project_id: string; source_conversation_id: string; source_conversation_name: string; published_at_ms: string; material: MaterialView };
export type MaterialPage = { items: MaterialView[]; total: number; next_after: string | null };
/** Bounded relation index. Detail-only fields stay absent rather than appearing empty. */
export type MaterialIndex = Pick<MaterialView, 'material_id' | 'version' | 'latest_version' | 'title' | 'category' | 'kind' | 'created_at_ms'> & {
  has_origin: boolean; content: Pick<MaterialView['content'], 'preview' | 'media_type'>;
};
export type MaterialInput = MaterialRef & {
  title: string; kind: MaterialView['kind']; delivered_turn_id: string | null; adopted_turn_id: string | null;
};
export type MaterialInputGroup = {
  revision: number; selection_version: string | null; inputs: MaterialInput[];
  delivered_turn_id: string | null; revision_adopted: boolean;
};
export type RunMaterialIndex = { run_id: string; revision: number; adopted_revision: number; input_groups_total: number; outputs_total: number };
export type RunMaterials = {
  task_id: string; run_id: string; revision: number; adopted_revision: number;
  input_groups: MaterialInputGroup[]; input_groups_total: number; input_groups_next_before: number | null;
  outputs: MaterialIndex[]; outputs_total: number; outputs_next_after: string | null;
};
export type RunMaterialsQuery = { input_before?: number; input_limit?: number; outputs_after?: string; outputs_limit?: number };
export type TaskMaterials = {
  task_id: string; task_version: string; revision: number; version: string;
  inputs: MaterialIndex[]; editable: boolean; edit_blocker: string | null;
  runs: RunMaterialIndex[]; runs_total: number; runs_next_after: string | null;
};
export type TaskMaterialsWrite = {
  command_id: string; expected_task_version: string; expected_version: string; inputs: MaterialRef[];
};
/** A saved convention revision is a proposal until this conversation adopts its exact version. */
export type ProjectConventionAdoption = {
  material: MaterialRef; title: string; adopted_by: MaterialAuthor; adopted_at_ms: string;
  source_turn_id: string | null; shared_source: MaterialView['shared_source']; change_note: string;
};
export type ProjectConventionItem = {
  material_id: string; title: string; latest_version: string; latest_is_convention: boolean;
  latest_author: MaterialAuthor; adoption: ProjectConventionAdoption | null; adopted_utf8_bytes: number;
};
export type ProjectConventions = {
  conversation_id: string; items: ProjectConventionItem[]; adopted_count: number; adopted_utf8_bytes: number;
  max_conventions: number; max_convention_utf8_bytes: number; max_adopted_utf8_bytes: number;
};
export type ProjectConventionAdopt = {
  command_id: string; material_id: string; version: string; expected_adopted_version: string | null; change_note: string;
};
export type ProjectConventionClear = {
  command_id: string; material_id: string; expected_adopted_version: string; change_note: string;
};
