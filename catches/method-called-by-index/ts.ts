// show
function addFee(items: number[], fee: number): void {
  items["push"](fee);
}
// end show

const cart = [10, 20];
addFee(cart, 5);
console.log("cart has", cart.length, "items");
