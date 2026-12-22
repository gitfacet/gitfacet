/** A gateway write could not proceed at the requested upstream head. */
export class GatewayWriteError extends Error {
  status: number;

  constructor(status: number, message: string) {
    super(message);
    this.name = "GatewayWriteError";
    this.status = status;
  }
}
