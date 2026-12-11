import type { CampaignView, RoomCampaigns, RoomTaskProject } from './api';

export interface TaskCampaign {
  project: RoomTaskProject | null;
  /** The live campaign that works in the task's project, if the room has one. */
  campaign: CampaignView | null;
}

/** KT-2354 — the campaign a task launches in: the room's campaign of the
 *  task's project, else one started without a project, as the server picks it.
 *  A task with no single project reads the first, which says why. */
export function campaignForTask(room: RoomCampaigns | null, taskId: string): TaskCampaign {
  const project = room?.tasks.find(task => task.task_id === taskId) ?? null;
  const campaigns = room?.campaigns ?? [];
  const own = project?.project_id;
  const campaign = own
    ? campaigns.find(view => view.run.project_id === own)
      ?? campaigns.find(view => view.run.project_id === null)
    : campaigns[0];
  return { project, campaign: campaign ?? null };
}
